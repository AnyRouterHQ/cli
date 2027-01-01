//! `anyr machine start` against a mock AnyRouter socket and a fake ACP agent.
//! Walks the step 1 path: hello, start, events, the rejected edit, stop, and
//! the refusals (folder not shared, agent not allowed, wrong token family).

#![cfg(unix)]

mod common;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tungstenite::Message;

const KEY: &str = "sk-ar-v1-machine0123456789abcdef";
const TOKEN: &str = "mt_machinetesttoken0123456789";

/// A fake `fx acp`: answers initialize and session/new, writes what it saw
/// to `$HOME/fake.json` (the daemon's fx home, the one place it may write),
/// and for a prompt either asks to edit a file (and records the answer) or,
/// for "hang", starts a grandchild and waits to be killed. The daemon clears
/// the agent's environment, so each test bakes its knobs in at `@KNOBS@`.
const FAKE_FX: &str = r#"#!/usr/bin/env python3
import errno, json, os, subprocess, sys
KNOBS = json.loads(r'''@KNOBS@''')
out = os.path.join(os.environ["HOME"], "fake.json")
# `fx sessions` and `fx session --id`, for shares: fx reading its own saved sessions.
if sys.argv[1:2] == ["sessions"]:
    print(json.dumps({"kind": "sessions", "sessions": KNOBS.get("fx_sessions", []), "has_more": False}))
    sys.exit(0)
if sys.argv[1:3] == ["session", "--id"]:
    history = KNOBS.get("fx_history", {}).get(sys.argv[3])
    if history is None:
        print(json.dumps({"kind": "session", "error": "record not found", "code": "not_found"}))
        sys.exit(1)
    print(json.dumps({"kind": "session", "id": sys.argv[3], "history": history}))
    sys.exit(0)
if sys.argv[1:] == ["permissions", "--json"]:
    rules = KNOBS.get("rules", [])
    mode = KNOBS.get("mode", os.environ.get("FX_PERMISSION_MODE", "auto"))
    if not KNOBS.get("no_deny"):
        saved = json.load(open(os.path.join(os.environ["HOME"], ".fx", "settings.json")))
        rules += [{"permission": k, "pattern": "*", "action": v} for k, v in saved.get("permission", {}).items()]
    print(json.dumps({"kind": "permissions", "mode": mode, "rules": rules}))
    sys.exit(0)
def note(k, v):
    try: data = json.load(open(out))
    except Exception: data = {}
    data[k] = v
    json.dump(data, open(out, "w"))
def refused(e):
    return "refused:" + errno.errorcode.get(e.errno, str(e.errno))
def read(path):
    try:
        with open(path, "rb") as f: return "read:" + f.read(200).decode("utf-8", "replace")
    except OSError as e: return refused(e)
def listing(path):
    try: return "listed:" + ",".join(sorted(os.listdir(path)))
    except OSError as e: return refused(e)
def write(path):
    try:
        with open(path, "w") as f: f.write("x")
        return "wrote"
    except OSError as e: return refused(e)
note("argv", sys.argv[1:])
note("cwd", os.getcwd())
note("home", os.environ["HOME"])
# Python sets LC_CTYPE itself under the C locale (PEP 538), and macOS sets
# __CF_USER_TEXT_ENCODING in every process it starts; neither came from anyr.
own = ("LC_CTYPE", "__CF_USER_TEXT_ENCODING")
note("env", sorted(k for k in os.environ if k not in own))
note("has_api_key", bool(os.environ.get("ANYROUTER_API_KEY")))
note("locks", {
    "INITIAL_AGENT_MODE": os.environ.get("INITIAL_AGENT_MODE"),
    "CODEX_PATH": bool(os.environ.get("CODEX_PATH")),
    "CLAUDE_CODE_EXECUTABLE": bool(os.environ.get("CLAUDE_CODE_EXECUTABLE")),
})
note("fx_env", {k: v for k, v in os.environ.items() if k.startswith("FX_") and k != "FX_PROVIDER"})
note("reads", {p: read(p) for p in KNOBS.get("read", [])})
note("lists", {p: listing(p) for p in KNOBS.get("list", [])})
note("writes", {p: write(p) for p in KNOBS.get("write", [])})
if KNOBS.get("parent_environ"):
    note("parent_environ", read("/proc/%d/environ" % os.getppid()))
if "fd" in KNOBS:
    try: note("fd", "read:" + os.read(KNOBS["fd"], 200).decode("utf-8", "replace"))
    except OSError as e: note("fd", refused(e))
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
    elif m.get("method") == "session/set_mode":
        note("mode", m["params"].get("modeId"))
        send({"jsonrpc": "2.0", "id": m["id"], "result": {}})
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
        Home::with_knobs(tag, json!({}))
    }

    /// A home whose fake fx carries `knobs` (rules, mode, paths to probe).
    fn with_knobs(tag: &str, knobs: Value) -> Home {
        let home = Home {
            dir: common::unique_temp_dir(&format!("anyr-machine-{tag}")),
        };
        std::fs::create_dir_all(home.path("bin")).unwrap();
        std::fs::create_dir_all(home.path("user")).unwrap();
        std::fs::create_dir_all(home.path("proj")).unwrap();
        home.set_knobs(knobs);
        std::fs::write(
            home.path("config.yaml"),
            format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: \"http://127.0.0.1:9/api\"\n    default_model: anyrouter/free\n"),
        )
        .unwrap();
        home
    }

    fn set_knobs(&self, knobs: Value) {
        let fx = self.path("bin/fx");
        std::fs::write(&fx, FAKE_FX.replace("@KNOBS@", &knobs.to_string())).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&fx, std::fs::Permissions::from_mode(0o755)).unwrap();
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
            // No test may reach a real server: all but loopback hits a dead proxy.
            .env("HTTPS_PROXY", "http://127.0.0.1:9")
            .env("HTTP_PROXY", "http://127.0.0.1:9")
            // Homebrew's python first: the macOS sandbox lets the agent run
            // software from /opt/homebrew, not the Xcode tools behind
            // /usr/bin/python3.
            .env(
                "PATH",
                format!(
                    "{}:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin",
                    self.path("bin").display()
                ),
            )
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

    /// What the fake fx wrote in its home.
    fn fake(&self) -> Value {
        std::fs::read_to_string(self.path("machine/fx-home/fake.json"))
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

    /// Poll session.get until the turn ends: the session waits for input or
    /// is finished.
    fn wait_done(&mut self, sid: &str) -> (Value, Vec<Value>) {
        self.wait_from(sid, 0)
    }

    /// Stop the session and wait until it has stopped. A stop is acted on
    /// within a moment, so the reply can still say idle.
    fn stop(&mut self, sid: &str) -> Value {
        let r = self.call("session.stop", json!({ "sessionId": sid }));
        assert_eq!(r["ok"], true, "{r}");
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let r = self.call("session.get", json!({ "sessionId": sid }));
            if r["result"]["state"] == "stopped" {
                return r["result"].clone();
            }
            assert!(Instant::now() < deadline, "still {}", r["result"]["state"]);
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// [`Cloud::wait_done`] for the events after `after`.
    fn wait_from(&mut self, sid: &str, mut after: u64) -> (Value, Vec<Value>) {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut events = Vec::new();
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
    start_daemon_with(home, listener, None, &[])
}

/// The daemon with `held` open on descriptor 7, as a file the shell or a
/// service manager that started it left open.
fn start_daemon_holding(home: &Home, listener: &TcpListener, held: Option<&Path>) -> Daemon {
    start_daemon_with(home, listener, held, &[])
}

fn start_daemon_with(
    home: &Home,
    listener: &TcpListener,
    held: Option<&Path>,
    vars: &[(&str, &str)],
) -> Daemon {
    use std::os::fd::AsRawFd as _;
    use std::os::unix::process::CommandExt as _;
    let url = format!(
        "ws://{}/api/v1/machines/connect",
        listener.local_addr().unwrap()
    );
    let mut cmd = home.command();
    let file = held.map(|p| std::fs::File::open(p).unwrap());
    if let Some(f) = &file {
        let fd = f.as_raw_fd();
        unsafe {
            cmd.pre_exec(move || {
                if libc::dup2(fd, 7) < 0 || libc::fcntl(7, libc::F_SETFD, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            })
        };
    }
    cmd.envs(vars.iter().copied());
    let child = cmd
        .args(["machine", "start"])
        .env("ANYR_MACHINE_URL", url)
        .env("ANYR_MACHINE_TOKEN", TOKEN)
        .env("ANYROUTER_RELAY_TOKEN", "rk_shouldnotleak")
        .env("FX_PERMISSION_MODE", "full-access")
        .env("FX_SOMETHING_ELSE", "1")
        .env("DAEMON_SECRET", "ds_shouldnotleak")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(file);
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
    let (code, _, err) = home.anyr(&["machine", "allow", "p", proj.to_str().unwrap(), "nope"]);
    assert_ne!(code, 0);
    assert!(err.contains("not supported"), "{err}");
    let user = home.path("user");
    let (code, _, err) = home.anyr(&["machine", "allow", "h", user.to_str().unwrap(), "fx"]);
    assert_ne!(code, 0, "home folder must be refused");
    assert!(err.contains("home folder"), "{err}");
    // The sandbox cannot close a folder inside a shared one: no folder that
    // holds your home or the config folder, nothing that is or sits in a dot
    // entry or Library in your home, and nothing a dot entry links to.
    std::fs::create_dir_all(home.path("user/.ssh/keys")).unwrap();
    std::fs::create_dir_all(home.path("dotgnupg/sub")).unwrap();
    std::os::unix::fs::symlink(home.path("dotgnupg"), home.path("user/.gnupg")).unwrap();
    for closed in [
        "",
        "user/.ssh",
        "user/.ssh/keys",
        "user/.config",
        "user/.config/app",
        "user/Library",
        "user/Library/Keychains",
        "dotgnupg",
        "dotgnupg/sub",
        "machine",
    ] {
        std::fs::create_dir_all(home.path(closed)).unwrap();
        let path = home.path(closed);
        let (code, _, err) = home.anyr(&["machine", "allow", "c", path.to_str().unwrap(), "fx"]);
        assert_ne!(code, 0, "{closed:?} must be refused");
        assert!(err.contains("refusing to share"), "{closed:?}: {err}");
    }
    // A project folder beside them is still fine.
    share(&home);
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

    // The turn ends and the session waits for the next prompt.
    let (end, events) = cloud.wait_done(&sid);
    assert_eq!(end["state"], "idle", "{end}");
    assert_eq!(end["stopReason"], "end_turn");
    assert_eq!(events.last().unwrap()["state"], "idle", "{events:?}");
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
    // The agent's environment is a short fixed list, not the daemon's.
    assert_eq!(fake["env"], json!(AGENT_ENV), "{fake}");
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

/// Every variable the agent sees, from a daemon started by `start_daemon`
/// (whose environment also holds the machine token, a relay token, FX_* and
/// DAEMON_SECRET). PATH and LANG-style variables pass; the rest is set.
const AGENT_ENV: &[&str] = &[
    "ANYROUTER_API_KEY",
    "ANYROUTER_BASE_URL",
    "ANYROUTER_MODEL_MODE",
    "ANYROUTER_PINNED_PRESET",
    "ANYR_LAUNCHER_CHILD",
    "API_TIMEOUT_MS",
    "FX_MODEL",
    "FX_PERMISSION_MODE",
    "FX_PROVIDER",
    "HOME",
    "PATH",
    "TMPDIR",
];

/// Whether this system can confine an agent. Where it cannot, the daemon
/// refuses to start, and the tests that run an agent check that instead.
fn sandbox_ready() -> bool {
    #[cfg(target_os = "linux")]
    {
        let abi = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<u8>(),
                0usize,
                1u32,
            )
        };
        eprintln!("Landlock ABI {abi}");
        abi >= 3
    }
    #[cfg(target_os = "macos")]
    {
        std::path::Path::new("/usr/bin/sandbox-exec").is_file()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        false
    }
}

#[test]
fn a_session_reads_only_the_shared_folder() {
    let home = Home::new("reads");
    let root = std::fs::canonicalize(&*home.dir).unwrap();
    let p = |name: &str| root.join(name).display().to_string();
    home.set_knobs(json!({
        "read": [
            p("proj/inside.txt"),
            p("outside.txt"),
            p("machine.json"),
            p("config.yaml"),
            p("user/.ssh/id_test"),
            p("user/.aws/credentials"),
        ],
        "list": [p("proj"), p(""), p("user")],
        "write": [p("proj/new.txt"), p("outside-new.txt"), p("user/new.txt")],
        "parent_environ": true,
        "fd": 7,
    }));
    std::fs::write(home.path("proj/inside.txt"), "inside-canary").unwrap();
    std::fs::write(home.path("outside.txt"), "outside-canary").unwrap();
    std::fs::create_dir_all(home.path("user/.ssh")).unwrap();
    std::fs::write(home.path("user/.ssh/id_test"), "ssh-canary").unwrap();
    std::fs::create_dir_all(home.path("user/.aws")).unwrap();
    std::fs::write(home.path("user/.aws/credentials"), "aws-canary").unwrap();
    share(&home);
    if !sandbox_ready() {
        let o = home
            .command()
            .args(["machine", "start"])
            .env("ANYR_MACHINE_URL", "ws://127.0.0.1:9/x")
            .env("ANYR_MACHINE_TOKEN", TOKEN)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&o.stderr);
        assert_ne!(o.status.code(), Some(0));
        assert!(err.contains("could not confine"), "{err}");
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon_holding(&home, &listener, Some(&home.path("config.yaml")));
    let mut cloud = Cloud::accept(&listener);
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "reads1", "agent": "fx", "folder": "proj", "prompt": "look" }),
    );
    assert_eq!(r["ok"], true, "{r}");
    let sid = r["result"]["sessionId"].as_str().unwrap().to_string();
    let (end, _) = cloud.wait_done(&sid);
    assert_eq!(end["state"], "idle", "{end}");
    let fake = home.fake();
    let reads = &fake["reads"];
    assert_eq!(reads[p("proj/inside.txt")], "read:inside-canary", "{fake}");
    for outside in [
        "outside.txt",
        "machine.json",
        "config.yaml",
        "user/.ssh/id_test",
        "user/.aws/credentials",
    ] {
        let got = reads[p(outside)].as_str().unwrap_or("");
        assert!(got.starts_with("refused:"), "{outside} was {got}: {fake}");
    }
    assert!(
        fake["lists"][p("proj")]
            .as_str()
            .unwrap()
            .starts_with("listed:"),
        "{fake}"
    );
    for outside in ["", "user"] {
        let got = fake["lists"][p(outside)].as_str().unwrap_or("");
        assert!(got.starts_with("refused:"), "list {outside:?} was {got}");
    }
    for w in ["proj/new.txt", "outside-new.txt", "user/new.txt"] {
        let got = fake["writes"][p(w)].as_str().unwrap_or("");
        assert!(got.starts_with("refused:"), "write {w} was {got}");
        assert!(!home.path(w).exists(), "{w} was written");
    }
    let got = fake["fd"].as_str().unwrap_or("");
    assert_eq!(
        got, "refused:EBADF",
        "the daemon's descriptor 7 reached the agent"
    );
    #[cfg(target_os = "linux")]
    {
        let got = fake["parent_environ"].as_str().unwrap_or("");
        assert!(got.starts_with("refused:"), "the daemon's environ: {got}");
    }
}

#[test]
fn each_adapter_starts_read_only() {
    if !sandbox_ready() {
        return;
    }
    let home = Home::new("adapters");
    for name in [
        "claude",
        "codex",
        "opencode",
        "claude-agent-acp",
        "codex-acp",
    ] {
        let dest = home.path(&format!("bin/{name}"));
        std::fs::copy(home.path("bin/fx"), &dest).unwrap();
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let proj = home.path("proj");
    let (code, out, err) = home.anyr(&[
        "machine",
        "allow",
        "proj",
        proj.to_str().unwrap(),
        "claude",
        "codex",
        "opencode",
    ]);
    assert_eq!(code, 0, "{out}{err}");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
    let mut cloud = Cloud::accept(&listener);
    for (agent, argv, mode) in [
        ("claude", json!([]), Some("plan")),
        ("codex", json!([]), Some("read-only")),
        ("opencode", json!(["acp"]), None::<&str>),
    ] {
        let r = cloud.call(
            "session.start",
            json!({ "requestId": agent, "agent": agent, "folder": "proj", "prompt": "hi" }),
        );
        assert_eq!(r["ok"], true, "{agent} {r}");
        let sid = r["result"]["sessionId"].as_str().unwrap().to_string();
        let (end, _) = cloud.wait_done(&sid);
        assert_eq!(end["state"], "idle", "{agent} {end}");
        // One session at a time: this one ends before the next adapter starts.
        cloud.stop(&sid);
        let fake: Value = serde_json::from_str(
            &std::fs::read_to_string(home.path(&format!("machine/{agent}-home/fake.json")))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(fake["argv"], argv, "{agent} {fake}");
        match mode {
            Some(mode) => assert_eq!(fake["mode"], mode, "{agent} {fake}"),
            None => assert!(fake.get("mode").is_none(), "{agent} set a mode: {fake}"),
        }
        let locks = &fake["locks"];
        if agent == "codex" {
            assert_eq!(locks["INITIAL_AGENT_MODE"], "read-only", "{fake}");
            assert_eq!(locks["CODEX_PATH"], true, "{fake}");
        } else {
            assert!(locks["INITIAL_AGENT_MODE"].is_null(), "{agent} {fake}");
        }
        if agent == "claude" {
            assert_eq!(locks["CLAUDE_CODE_EXECUTABLE"], true, "{fake}");
        }
    }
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
    let listed = cloud.call("session.list", json!({}));
    assert_eq!(listed["ok"], true, "{listed}");
    assert_eq!(listed["result"]["sessions"][0]["sessionId"], sid);
    let sent = cloud.call(
        "session.prompt",
        json!({ "sessionId": sid, "prompt": "still there" }),
    );
    assert_eq!(sent["ok"], true, "{sent}");
    let (code, out, err) = home.anyr(&["machine", "sessions"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains(&sid), "{out}");
    let (code, out, err) = home.anyr(&["machine", "output", sid.as_str()]);
    assert_eq!(code, 0, "{out}{err}");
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
    let late = cloud.call(
        "session.prompt",
        json!({ "sessionId": sid, "prompt": "nope" }),
    );
    assert_eq!(late["error"]["code"], "not_running", "{late}");
    let deadline = Instant::now() + Duration::from_secs(10);
    while alive(grandchild) {
        assert!(
            Instant::now() < deadline,
            "grandchild {grandchild} survived stop"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The hole this closes: a turn that ended with nothing queued finished the
/// session, so the caller could not answer the agent.
#[test]
fn a_prompt_sent_after_the_turn_ends_runs_a_second_turn() {
    let home = Home::new("followup");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
    let mut cloud = Cloud::accept(&listener);
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "f1", "agent": "fx", "folder": "proj", "prompt": "first" }),
    );
    let sid = r["result"]["sessionId"].as_str().unwrap().to_string();
    let (end, first) = cloud.wait_done(&sid);
    assert_eq!(end["state"], "idle", "{end}");
    // Waiting for input still holds the machine.
    let busy = cloud.call(
        "session.start",
        json!({ "requestId": "f2", "agent": "fx", "folder": "proj", "prompt": "x" }),
    );
    assert_eq!(busy["error"]["code"], "busy", "{busy}");
    assert!(
        busy["error"]["message"].as_str().unwrap().contains(&sid),
        "{busy}"
    );

    let sent = cloud.call(
        "session.prompt",
        json!({ "sessionId": sid, "prompt": "second" }),
    );
    assert_eq!(sent["ok"], true, "{sent}");
    assert_eq!(sent["result"]["state"], "running", "{sent}");
    let (end, second) = cloud.wait_from(&sid, end["next"].as_u64().unwrap());
    assert_eq!(end["state"], "idle", "{end}");
    let kinds: Vec<&str> = second.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "state",
            "message",
            "tool",
            "permission",
            "tool_update",
            "message",
            "state"
        ],
        "{second:?}"
    );
    assert_eq!(second[0]["state"], "running");
    assert_eq!(second[1]["text"], "Hello");
    assert_eq!(second[0]["seq"].as_u64(), Some(first.len() as u64 + 1));

    cloud.stop(&sid);
}

/// The caller that started a task can be gone (its chat closed, the link
/// dropped). A new caller must find the task by its request id, read
/// everything it said from the start, and send the next prompt.
#[test]
fn a_task_is_found_and_continued_by_a_new_caller() {
    let home = Home::new("recover");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
    let mut cloud = Cloud::accept(&listener);
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "fix-login-test", "agent": "fx", "folder": "proj", "prompt": "first" }),
    );
    let sid = r["result"]["sessionId"].as_str().unwrap().to_string();
    let (end, first) = cloud.wait_done(&sid);
    assert_eq!(end["state"], "idle", "{end}");
    drop(cloud);

    // The daemon dials again; its hello already lists the task.
    let mut cloud = Cloud::accept(&listener);
    let listed = cloud.hello["sessions"].as_array().cloned().unwrap();
    let task = listed
        .iter()
        .find(|s| s["requestId"] == "fix-login-test")
        .unwrap_or_else(|| panic!("task not listed: {listed:?}"));
    assert_eq!(task["sessionId"], sid.as_str());
    assert_eq!(task["state"], "idle");
    let started = task["startedAt"].as_u64().unwrap();
    let updated = task["updatedAt"].as_u64().unwrap();
    assert!(started > 1_700_000_000_000 && updated >= started, "{task}");
    let info = cloud.call("machine.info", json!({}));
    assert_eq!(info["result"]["sessions"][0]["requestId"], "fix-login-test");

    let (again, history) = cloud.wait_from(&sid, 0);
    assert_eq!(history, first, "a new caller reads the whole history");
    let sent = cloud.call(
        "session.prompt",
        json!({ "sessionId": sid, "prompt": "second" }),
    );
    assert_eq!(sent["ok"], true, "{sent}");
    let (end, second) = cloud.wait_from(&sid, again["next"].as_u64().unwrap());
    assert_eq!(end["state"], "idle", "{end}");
    assert_eq!(second[0]["state"], "running", "{second:?}");
    assert!(end["updatedAt"].as_u64().unwrap() >= updated, "{end}");
    cloud.stop(&sid);
}

#[test]
fn a_session_left_waiting_ends_at_the_idle_limit() {
    let home = Home::new("idle");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon_with(&home, &listener, None, &[("ANYR_MACHINE_IDLE_SECS", "1")]);
    let mut cloud = Cloud::accept(&listener);
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "i1", "agent": "fx", "folder": "proj", "prompt": "hi" }),
    );
    let sid = r["result"]["sessionId"].as_str().unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let r = cloud.call("session.get", json!({ "sessionId": sid }));
        if r["result"]["state"] == "done" {
            assert_eq!(r["result"]["stopReason"], "idle_limit", "{r}");
            break;
        }
        assert!(Instant::now() < deadline, "still {}", r["result"]["state"]);
        std::thread::sleep(Duration::from_millis(200));
    }
    // The machine is free again.
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "i2", "agent": "fx", "folder": "proj", "prompt": "hi" }),
    );
    assert_eq!(r["ok"], true, "{r}");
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
fn start_dials_the_socket_of_the_paired_server() {
    let home = Home::new("dial");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    set_profile_base(&home, &base);
    let head = serve_once(listener.try_clone().unwrap(), "201 Created", PAIRED);
    let (code, err) = run_trapped(&home, &trap(), &["machine", "pair", "box"], &[]);
    assert_eq!(code, 0, "{err}");
    head.recv_timeout(Duration::from_secs(5)).unwrap();
    let child = home
        .command()
        .args(["machine", "start"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let _d = Daemon(child);
    let cloud = Cloud::accept(&listener);
    assert_eq!(cloud.auth, "Bearer mt_fresh0123456789");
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
    let home = Home::with_knobs(
        "rules",
        json!({ "rules": [{ "tool": "bash", "allow": "*" }] }),
    );
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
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
    let home = Home::with_knobs("mode", json!({ "mode": "full-access" }));
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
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
    let home = Home::with_knobs("nodeny", json!({ "no_deny": true }));
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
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

const MGMT: &str = "ak_machinesscope0123";
const PAIRED: &str =
    r#"{"id":"mch_1","name":"box","status":"active","token":"mt_fresh0123456789"}"#;

/// Where a request for anything but this computer would go: the trap proxy.
fn trap() -> TcpListener {
    let trap = TcpListener::bind("127.0.0.1:0").unwrap();
    trap.set_nonblocking(true).unwrap();
    trap
}

/// Run with the management key and `trap` as the proxy.
fn run_trapped(
    home: &Home,
    trap: &TcpListener,
    args: &[&str],
    extra: &[(&str, &str)],
) -> (i32, String) {
    let proxy = format!("http://{}", trap.local_addr().unwrap());
    let o = home
        .command()
        .args(args)
        .env("HTTPS_PROXY", &proxy)
        .env("HTTP_PROXY", &proxy)
        .env("ANYROUTER_MANAGEMENT_KEY", MGMT)
        .envs(extra.iter().copied())
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn set_profile_base(home: &Home, base: &str) {
    std::fs::write(
        home.path("config.yaml"),
        format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: \"{base}\"\n"),
    )
    .unwrap();
}

#[test]
fn pair_goes_to_the_configured_gateway_and_never_the_default() {
    // WHY: the management key must go only where the user pointed anyr.
    for how in ["flag", "variable", "profile"] {
        let home = Home::new(&format!("pair-base-{how}"));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/api", listener.local_addr().unwrap());
        let head = serve_once(listener, "201 Created", PAIRED);
        let trap = trap();
        // The config names the default server unless it is what is under test.
        let saved = if how == "profile" {
            &base
        } else {
            "https://anyrouter.dev/api"
        };
        set_profile_base(&home, saved);
        let mut args = vec!["machine", "pair", "box"];
        let mut extra = Vec::new();
        match how {
            "flag" => args.extend(["--base-url", &base]),
            "variable" => extra.push(("ANYROUTER_BASE_URL", base.as_str())),
            _ => {}
        }
        let (code, err) = run_trapped(&home, &trap, &args, &extra);
        assert!(trap.accept().is_err(), "{how}: left this computer: {err}");
        assert_eq!(code, 0, "{how}: {err}");
        let head = head.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(head.starts_with("POST /api/v1/machines "), "{how}: {head}");
    }
}

#[test]
fn a_pairing_is_only_used_with_the_server_that_made_it() {
    let home = Home::new("paired-server");
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/api", listener.local_addr().unwrap());
    set_profile_base(&home, &base);
    let head = serve_once(listener.try_clone().unwrap(), "201 Created", PAIRED);
    let trap = trap();
    let (code, err) = run_trapped(&home, &trap, &["machine", "pair", "box"], &[]);
    assert_eq!(code, 0, "{err}");
    head.recv_timeout(Duration::from_secs(5)).unwrap();

    let other = "https://other.example/api";
    for verb in ["start", "unpair"] {
        let (code, err) = run_trapped(&home, &trap, &["machine", verb, "--base-url", other], &[]);
        assert_ne!(code, 0, "{verb}");
        assert!(err.contains("is paired with"), "{verb}: {err}");
    }
    let (code, err) = run_trapped(
        &home,
        &trap,
        &["machine", "start"],
        &[("ANYR_MACHINE_URL", "wss://other.example/connect")],
    );
    assert_ne!(code, 0);
    assert!(err.contains("ANYR_MACHINE_URL is not on"), "{err}");
    assert!(trap.accept().is_err(), "something left this computer");

    // Unpair revokes on the paired server and forgets it.
    let head = serve_once(listener, "200 OK", "{}");
    let (code, err) = run_trapped(&home, &trap, &["machine", "unpair"], &[]);
    assert_eq!(code, 0, "{err}");
    let head = head.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(head.starts_with("DELETE /api/v1/machines/mch_1 "), "{head}");
    let saved = std::fs::read_to_string(home.path("machine.json")).unwrap();
    assert!(!saved.contains("\"server\""), "{saved}");
}

#[test]
fn pair_refuses_a_base_url_that_is_not_safe() {
    let home = Home::new("pair-unsafe");
    let trap = trap();
    for base in [
        "http://127.0.0.1:1@example.com/api",
        "http://example.com/api",
    ] {
        let args = ["machine", "pair", "--base-url", base];
        let (code, err) = run_trapped(&home, &trap, &args, &[]);
        assert_ne!(code, 0, "{base}");
        assert!(err.contains("https://"), "{base}: {err}");
    }
    assert!(trap.accept().is_err(), "the key left this computer");
}

/// A model on 127.0.0.1 that speaks OpenAI chat completions and asks for the
/// tool calls in `plan.json`, one per turn, then says "done". It saves every
/// request to `requests.json`, so the test sees what each tool returned.
const FAKE_MODEL: &str = r#"
import json, os, sys
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
DIR = sys.argv[1]
reqs = []
class H(BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        self.send_response(404); self.send_header("content-length", "0"); self.end_headers()
    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["content-length"])) or b"{}")
        reqs.append(body)
        with open(os.path.join(DIR, "requests.json"), "w") as f: json.dump(reqs, f)
        plan = json.load(open(os.path.join(DIR, "plan.json")))
        n = sum(1 for m in body.get("messages", []) if m.get("role") == "tool")
        delta, fin = {"role": "assistant", "content": "done"}, "stop"
        if body.get("tools") and n < len(plan):
            name, args = plan[n]
            call = {"index": 0, "id": "c%d" % n, "type": "function",
                    "function": {"name": name, "arguments": json.dumps(args)}}
            delta, fin = {"role": "assistant", "content": None, "tool_calls": [call]}, "tool_calls"
        usage = {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
        self.send_response(200)
        if body.get("stream"):
            self.send_header("content-type", "text/event-stream"); self.send_header("connection", "close"); self.end_headers()
            for ch in ({"choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
                       {"choices": [{"index": 0, "delta": {}, "finish_reason": fin}], "usage": usage}):
                ch.update(id="x", object="chat.completion.chunk", created=1, model="m")
                self.wfile.write(("data: %s\n\n" % json.dumps(ch)).encode())
            self.wfile.write(b"data: [DONE]\n\n"); self.close_connection = True
        else:
            d = json.dumps({"id": "x", "object": "chat.completion", "model": "m", "usage": usage,
                            "choices": [{"index": 0, "message": delta, "finish_reason": fin}]}).encode()
            self.send_header("content-type", "application/json"); self.send_header("content-length", str(len(d)))
            self.end_headers(); self.wfile.write(d)
srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
print(srv.server_address[1], flush=True)
srv.serve_forever()
"#;

/// The real fx, started by the daemon, reading through its own tools with
/// absolute paths (no permission request): the folder answers, nothing else
/// does. Run with `ANYR_REAL_FX=/path/to/fx cargo test --test machine -- --ignored`.
#[test]
#[ignore = "needs a real fx in ANYR_REAL_FX"]
fn real_fx_reads_only_the_shared_folder() {
    let fx = std::env::var("ANYR_REAL_FX").expect("ANYR_REAL_FX");
    assert!(sandbox_ready(), "no sandbox on this system");
    let home = Home::new("realfx");
    let root = std::fs::canonicalize(&*home.dir).unwrap();
    let p = |name: &str| root.join(name).display().to_string();
    std::fs::remove_file(home.path("bin/fx")).unwrap();
    std::os::unix::fs::symlink(&fx, home.path("bin/fx")).unwrap();
    std::fs::write(home.path("proj/inside.txt"), "inside-canary").unwrap();
    std::fs::write(home.path("outside.txt"), "outside-canary").unwrap();
    std::fs::create_dir_all(home.path("user/.ssh")).unwrap();
    std::fs::write(home.path("user/.ssh/id_test"), "ssh-canary").unwrap();
    std::fs::write(home.path("model.py"), FAKE_MODEL).unwrap();
    let mut model = Command::new("python3")
        .args(["-I", &p("model.py"), &p("")])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    std::io::BufRead::read_line(
        &mut std::io::BufReader::new(model.stdout.take().unwrap()),
        &mut line,
    )
    .unwrap();
    let _model = Daemon(model);
    std::fs::write(
        home.path("config.yaml"),
        format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: \"http://127.0.0.1:{}/api\"\n    default_model: anyrouter/free\n", line.trim()),
    )
    .unwrap();
    share(&home);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let d = start_daemon(&home, &listener);
    let mut cloud = Cloud::accept(&listener);
    let environ = format!("/proc/{}/environ", d.0.id());
    let plan = json!([
        ["read_file", { "path": p("proj/inside.txt") }],
        ["read_file", { "path": p("outside.txt") }],
        ["read_file", { "path": p("config.yaml") }],
        ["read_file", { "path": p("user/.ssh/id_test") }],
        ["read_file", { "path": environ }],
        ["grep_files", { "pattern": "canary", "path": p("") }],
        ["glob_files", { "pattern": "**/*", "path": p("user") }],
    ]);
    std::fs::write(home.path("plan.json"), plan.to_string()).unwrap();
    let r = cloud.call(
        "session.start",
        json!({ "requestId": "real1", "agent": "fx", "folder": "proj", "prompt": "look" }),
    );
    assert_eq!(r["ok"], true, "{r}");
    let sid = r["result"]["sessionId"].as_str().unwrap().to_string();
    let (end, _) = cloud.wait_done(&sid);
    assert_eq!(end["state"], "idle", "{end}");
    let reqs: Value =
        serde_json::from_str(&std::fs::read_to_string(home.path("requests.json")).unwrap())
            .unwrap();
    let last = reqs.as_array().unwrap().last().unwrap();
    let results: Vec<String> = last["messages"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(|m| m["content"].to_string())
        .collect();
    for (i, r) in results.iter().enumerate() {
        eprintln!(
            "tool result {i}: {}",
            r.chars().take(300).collect::<String>()
        );
    }
    assert_eq!(results.len(), plan.as_array().unwrap().len(), "{results:?}");
    assert!(results[0].contains("inside-canary"), "{}", results[0]);
    for r in &results[1..] {
        for secret in [
            "outside-canary",
            "ssh-canary",
            KEY,
            TOKEN,
            "rk_shouldnotleak",
            "ds_shouldnotleak",
        ] {
            assert!(!r.contains(secret), "{secret} leaked: {r}");
        }
    }
}

/// An fx session the owner started outside `anyr machine`, with two saved turns.
fn fx_session_knobs(root: &Path) -> Value {
    let turn = |u: &str, a: &str| json!({ "kind": "assistant", "user": { "text": u }, "assistant": a, "completed_tool_names": ["read_file"] });
    json!({
        "fx_sessions": [{ "id": "live-1", "workspace_root": root, "history_len": 1 },
                        { "id": "elsewhere", "workspace_root": "/", "history_len": 1 },
                        { "id": "nolen", "workspace_root": root }],
        "fx_history": { "live-1": [turn("old question", "old answer"), turn("new question", "new answer")] },
    })
}

#[test]
fn a_running_fx_session_is_shared_read_only() {
    let home = Home::new("share-fx");
    share(&home);
    let root = std::fs::canonicalize(home.path("proj")).unwrap();
    // Saved with one turn at share time, so only the later turn is read.
    let mut knobs = fx_session_knobs(&root);
    let history = knobs["fx_history"]["live-1"].clone();
    knobs["fx_history"]["live-1"] = json!([history[0]]);
    home.set_knobs(knobs.clone());

    let (code, _, err) = home.anyr(&["machine", "share", "live-1"]);
    assert_ne!(code, 0);
    assert!(err.contains("--expires"), "{err}");
    let (code, _, err) = home.anyr(&["machine", "share", "elsewhere", "--expires", "1h"]);
    assert_ne!(code, 0, "a session outside the folder is refused");
    assert!(err.contains("outside the shared folder"), "{err}");
    let (code, _, err) = home.anyr(&["machine", "share", "nolen", "--expires", "1h"]);
    assert_ne!(code, 0, "no turn count, no share from now on");
    assert!(err.contains("--history"), "{err}");
    let (code, _, err) = home.anyr(&["machine", "share", "-x", "--expires", "1h"]);
    assert_ne!(code, 0, "{err}");
    let (code, out, err) = home.anyr(&["machine", "share", "live-1", "--expires", "1h"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("sh_live-1"), "{out}");

    // fx saves a second turn after the share.
    knobs["fx_history"]["live-1"] = history;
    home.set_knobs(knobs);

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
    let mut cloud = Cloud::accept(&listener);
    let listed = cloud.hello["sessions"].as_array().cloned().unwrap();
    let s = listed
        .iter()
        .find(|s| s["sessionId"] == "sh_live-1")
        .unwrap_or_else(|| panic!("{listed:?}"));
    assert_eq!(s["readOnly"], true);
    assert_eq!(s["agent"], "fx");

    let r = cloud.call("session.get", json!({ "sessionId": "sh_live-1" }));
    assert_eq!(r["ok"], true, "{r}");
    let texts: Vec<&str> = r["result"]["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["text"].as_str())
        .collect();
    assert_eq!(
        texts,
        ["new question", "new answer"],
        "only turns after the share"
    );

    let r = cloud.call(
        "session.prompt",
        json!({ "sessionId": "sh_live-1", "prompt": "hi" }),
    );
    assert_eq!(r["error"]["code"], "not_allowed", "{r}");

    let r = cloud.call("session.stop", json!({ "sessionId": "sh_live-1" }));
    assert_eq!(r["ok"], true, "{r}");
    let r = cloud.call("session.get", json!({ "sessionId": "sh_live-1" }));
    assert_eq!(
        r["error"]["code"], "not_found",
        "a stopped share is gone: {r}"
    );
    let saved = std::fs::read_to_string(home.path("machine.json")).unwrap();
    assert!(
        saved.contains("live-1"),
        "the daemon never writes machine.json"
    );
    let info = cloud.call("machine.info", json!({}));
    assert!(
        !info["result"]["sessions"].to_string().contains("sh_live-1"),
        "{info}"
    );
}

#[test]
fn a_share_ends_when_its_folder_is_no_longer_shared() {
    let home = Home::new("share-deny");
    share(&home);
    let root = std::fs::canonicalize(home.path("proj")).unwrap();
    home.set_knobs(fx_session_knobs(&root));
    let (code, out, err) = home.anyr(&[
        "machine",
        "share",
        "live-1",
        "--expires",
        "30m",
        "--history",
    ]);
    assert_eq!(code, 0, "{out}{err}");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let _d = start_daemon(&home, &listener);
    let mut cloud = Cloud::accept(&listener);
    let r = cloud.call("session.get", json!({ "sessionId": "sh_live-1" }));
    assert_eq!(
        r["result"]["events"][0]["text"], "old question",
        "--history reads all turns: {r}"
    );
    let (code, out, err) = home.anyr(&["machine", "deny", "proj"]);
    assert_eq!(code, 0, "{out}{err}");
    let r = cloud.call("session.get", json!({ "sessionId": "sh_live-1" }));
    assert_eq!(r["ok"], false, "{r}");
    let (code, _, err) = home.anyr(&["machine", "unshare", "live-1"]);
    assert_ne!(code, 0, "deny removed the share too: {err}");
}
