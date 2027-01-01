//! One agent session over ACP (JSON-RPC lines on the agent's stdin/stdout).
//!
//! The client side offers nothing: no file system, no terminal. Every
//! `session/request_permission` is answered with a reject option, so the
//! agent can read but cannot edit or run commands. It runs in the OS sandbox
//! of `super::confine`: it reads the shared folder, its own home and system
//! files, and nothing else, with a short fixed environment. fx runs web
//! tools without asking, so its home's settings deny them. Output becomes
//! numbered events the cloud reads with a cursor; chunks are joined so a
//! caller does not page through one event per token.

use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// Follow-ups that may wait for the running turn. A loop of sends cannot
/// queue more spend than this.
pub(crate) const MAX_QUEUE: usize = 2;
const HANDSHAKE_LIMIT: Duration = Duration::from_secs(60);
const STOP_GRACE: Duration = Duration::from_secs(3);
const MAX_EVENTS: usize = 2_000;
const MAX_EVENT_TEXT: usize = 4_000;
/// fx tools that send what the model chooses to a host it chooses, and never
/// ask first. Only a deny rule stops them.
const FX_DENIED: &[&str] = &["web_fetch", "web_search"];
/// Variables the agent must never see: the machine's own credentials.
const SCRUB_ENV: &[&str] = &[
    "ANYR_MACHINE_TOKEN",
    "ANYROUTER_RELAY_TOKEN",
    "ANYROUTER_MANAGEMENT_KEY",
];
/// The only variables taken from the daemon's environment. Everything else
/// the agent sees is set here: its launch settings, HOME and TMPDIR.
const PASS_ENV: &[&str] = &["PATH", "LANG", "LC_ALL", "LC_CTYPE", "TZ"];

/// A proxy is a second hop, and it can be pointed at a service on this
/// machine. Drop every form (`HTTP_PROXY`, `ALL_PROXY`, `no_proxy`, ...).
fn proxy_env(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    key == "no_proxy" || key.ends_with("_proxy")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum State {
    Starting,
    Running,
    /// A turn ended and the agent waits for the next prompt.
    Idle,
    Done,
    Failed,
    Stopped,
    TimedOut,
}

impl State {
    pub(crate) fn name(self) -> &'static str {
        match self {
            State::Starting => "starting",
            State::Running => "running",
            State::Idle => "idle",
            State::Done => "done",
            State::Failed => "failed",
            State::Stopped => "stopped",
            State::TimedOut => "timed_out",
        }
    }

    pub(crate) fn active(self) -> bool {
        matches!(self, State::Starting | State::Running | State::Idle)
    }
}

/// What the cloud may read about a session. Prompts are not kept here.
#[derive(Debug)]
pub(crate) struct Record {
    pub id: String,
    pub request_id: String,
    pub agent: String,
    pub folder: String,
    pub state: State,
    pub stop_reason: Option<String>,
    pub error: Option<String>,
    events: Vec<Value>,
    next_seq: u64,
    /// Message text not yet cut into an event.
    pending: String,
    pub dropped: u64,
    pub stop_requested: bool,
    pub pgid: Option<i32>,
    /// Follow-up prompts sent while a turn is still running.
    queue: VecDeque<String>,
    /// ACP mode set once, before the first prompt. None for agents with no mode.
    mode: Option<String>,
    /// Unix milliseconds: when the session started and when it last changed,
    /// so a caller that lost its session id can find the task again.
    started_ms: u64,
    updated_ms: u64,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Record {
    pub(crate) fn new(id: String, request_id: String, agent: String, folder: String) -> Self {
        Self {
            id,
            request_id,
            agent,
            folder,
            state: State::Starting,
            stop_reason: None,
            error: None,
            events: Vec::new(),
            next_seq: 1,
            pending: String::new(),
            dropped: 0,
            stop_requested: false,
            pgid: None,
            queue: VecDeque::new(),
            mode: None,
            started_ms: now_ms(),
            updated_ms: now_ms(),
        }
    }

    fn push(&mut self, mut ev: Value) {
        if self.events.len() >= MAX_EVENTS {
            self.dropped += 1;
            return;
        }
        ev["seq"] = json!(self.next_seq);
        self.next_seq += 1;
        self.updated_ms = now_ms();
        self.events.push(ev);
    }

    fn flush(&mut self) {
        if !self.pending.is_empty() {
            let text = std::mem::take(&mut self.pending);
            self.push(json!({ "kind": "message", "text": text }));
        }
    }

    fn add_text(&mut self, text: &str) {
        self.updated_ms = now_ms();
        self.pending.push_str(text);
        if self.pending.len() >= MAX_EVENT_TEXT {
            let cut = floor_char_boundary(&self.pending, MAX_EVENT_TEXT);
            let rest = self.pending.split_off(cut);
            self.flush();
            self.pending = rest;
        }
    }

    pub(crate) fn event(&mut self, ev: Value) {
        self.flush();
        self.push(ev);
    }

    pub(crate) fn finish(
        &mut self,
        state: State,
        stop_reason: Option<String>,
        error: Option<String>,
    ) {
        if !self.state.active() {
            return;
        }
        self.state = state;
        self.stop_reason = stop_reason.clone();
        self.error = error.clone();
        self.event(json!({
            "kind": "state", "state": state.name(), "stopReason": stop_reason, "error": error,
        }));
    }

    /// Events after `after`, at most `limit`. Pending text is cut first so a
    /// reader sees everything said so far.
    pub(crate) fn read(&mut self, after: u64, limit: usize) -> (Vec<Value>, u64, bool) {
        self.flush();
        let page: Vec<Value> = self
            .events
            .iter()
            .filter(|e| e["seq"].as_u64().unwrap_or(0) > after)
            .take(limit)
            .cloned()
            .collect();
        let next = page.last().and_then(|e| e["seq"].as_u64()).unwrap_or(after);
        let more = self
            .events
            .last()
            .and_then(|e| e["seq"].as_u64())
            .unwrap_or(0)
            > next;
        (page, next, more)
    }

    pub(crate) fn summary(&self) -> Value {
        json!({
            "sessionId": self.id, "requestId": self.request_id, "agent": self.agent,
            "folder": self.folder, "startedAt": self.started_ms, "updatedAt": self.updated_ms,
            "state": self.state.name(), "stopReason": self.stop_reason, "error": self.error,
            "droppedEvents": self.dropped, "queued": self.queue.len(),
        })
    }
}

fn floor_char_boundary(s: &str, at: usize) -> usize {
    let mut i = at.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn cap(s: &str, n: usize) -> String {
    s[..floor_char_boundary(s, n)].to_string()
}

/// How to start one agent: fixed here, never from the cloud.
pub(crate) struct Launch {
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub cwd: PathBuf,
    /// The agent's own HOME, the one place it may write.
    pub home: PathBuf,
    pub log: PathBuf,
    pub limits: Limits,
    /// Which agent this is. Only fx takes `FX_PERMISSION_MODE`.
    pub agent: String,
    /// ACP mode set before the first prompt, when the agent has one.
    pub mode: Option<String>,
    /// The model gateway anyr resolved (`resolve_base_url`), or none when the
    /// agent should have no network. Never a value from [`Self::env`]: Claude,
    /// Codex and opencode do not set `ANYROUTER_BASE_URL`, and a folder can
    /// point `ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL` or a config file elsewhere.
    pub gateway: Option<String>,
}

/// How long a session may run. Starting values from the design.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Limits {
    /// One turn, from prompt to answer.
    pub turn: Duration,
    /// Waiting for the next prompt after a turn ends.
    pub idle: Duration,
    /// The whole session, turns and waits together.
    pub session: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            turn: Duration::from_secs(30 * 60),
            idle: Duration::from_secs(30 * 60),
            session: Duration::from_secs(2 * 60 * 60),
        }
    }
}

pub(crate) type Shared = Arc<Mutex<Record>>;

enum Msg {
    Response(u64, Result<Value, String>),
    Eof,
}

/// Start the agent and drive one prompt to its end on a new thread.
pub(crate) fn spawn(launch: Launch, prompt: String, rec: Shared) -> Result<(), String> {
    let mut child = start_child(&launch)?;
    let pid = child.id() as i32;
    rec.lock().unwrap().pgid = Some(pid);
    let stdin = Arc::new(Mutex::new(child.stdin.take().expect("piped stdin")));
    let stdout = child.stdout.take().expect("piped stdout");
    let (tx, rx) = mpsc::channel();
    {
        let rec = rec.clone();
        let stdin = stdin.clone();
        std::thread::spawn(move || read_agent(BufReader::new(stdout), stdin, rec, tx));
    }
    let cwd = launch.cwd.display().to_string();
    let limits = launch.limits;
    rec.lock().unwrap().mode = launch.mode.clone();
    std::thread::spawn(move || drive(child, stdin, rx, rec, &cwd, prompt, limits));
    Ok(())
}

/// The agent's command, confined to the folder and its home, with a cleared
/// environment and fx held in ask mode. Nothing from the shell that started
/// the daemon passes but [`PASS_ENV`]: not its tokens, and not an `FX_*`
/// variable (`FX_PERMISSION_MODE=full-access`, say). Proxy variables are
/// dropped too. The network allowlist is [`Launch::gateway`], the base URL
/// anyr resolved before the agent starts. It is not taken from the launch
/// environment: that is a value the agent, or a file in the folder, can set.
fn agent_command(launch: &Launch) -> Result<Command, String> {
    let bin = std::fs::canonicalize(&launch.command)
        .map_err(|e| format!("could not resolve {}: {e}", launch.command))?;
    let gateway = launch.gateway.as_deref();
    let mut cmd = super::confine::command(&bin, &launch.cwd, &launch.home, gateway)?;
    cmd.current_dir(&launch.cwd).env_clear();
    for k in PASS_ENV {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    cmd.envs(
        launch
            .env
            .iter()
            .filter(|(k, _)| !SCRUB_ENV.contains(&k.as_str()) && !proxy_env(k)),
    );
    cmd.env("HOME", &launch.home)
        .env("TMPDIR", launch.home.join("tmp"));
    if launch.agent == "fx" {
        cmd.env("FX_PERMISSION_MODE", "ask");
    }
    Ok(cmd)
}

fn start_child(launch: &Launch) -> Result<Child, String> {
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    // The agent's stderr can quote files it read: owner-only, like log.jsonl.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let log = opts
        .open(&launch.log)
        .map_err(|e| format!("could not open {}: {e}", launch.log.display()))?;
    let mut cmd = agent_command(launch)?;
    cmd.args(&launch.args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        // Its own process group, so stop reaches every process it starts.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    cmd.spawn()
        .map_err(|e| format!("could not start {} in its sandbox: {e}", launch.command))
}

/// Make `home` new and empty (with its `tmp`), so nothing one session wrote
/// there, transcripts or approvals, is there for the next. A link in its
/// place is removed, not followed.
pub(crate) fn fresh_home(home: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(home) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => std::fs::remove_file(home)
            .map_err(|e| format!("could not clear {}: {e}", home.display()))?,
    }
    let tmp = home.join("tmp");
    for dir in [home, tmp.as_path()] {
        crate::config::ensure_private_dir(dir)
            .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    }
    Ok(())
}

/// Write the `$HOME` the daemon's fx runs in: the AnyRouter connection, the
/// session's model, and the deny rules. The whole file is written, never
/// merged, so nothing fx saved there (an approved MCP server, an allow
/// rule) survives. The user's own `~/.fx` is neither read nor changed.
pub(crate) fn fx_home(
    home: &Path,
    base_url: &str,
    model: &str,
    context_window: Option<i64>,
) -> Result<(), String> {
    use crate::spawn::{catalog_model_id, fx_connection, FX_CONNECTION};
    let model = catalog_model_id(model);
    let mut connection = fx_connection(base_url, "ANYROUTER_API_KEY", &model, &[]);
    if let Some(n) = context_window.filter(|n| *n > 0) {
        connection["model_metadata"][&model]["context_window"] = n.into();
    }
    // Filled by insert: `collect` into a JSON map compiles another sort.
    let mut deny = json!({});
    for tool in FX_DENIED {
        deny[*tool] = "deny".into();
    }
    crate::spawn::write_fx_settings(
        &home.join(".fx").join("settings.json"),
        &json!({
            "providers": { FX_CONNECTION: connection },
            "provider": FX_CONNECTION,
            "models": { FX_CONNECTION: model },
            "permission": deny,
            "auto_upgrade": false,
        }),
    )
}

/// An allow rule runs an action without a permission request, and a missing
/// deny rule leaves a web tool open. `fx permissions --json` lists the mode
/// and rules fx would use for this folder; anything but ask mode, deny rules
/// only and every [`FX_DENIED`] tool among them refuses the start.
pub(crate) fn fx_rules(launch: &Launch) -> Result<(), String> {
    let mut cmd = agent_command(launch)?;
    cmd.args(["permissions", "--json"])
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let out = cmd
        .output()
        .map_err(|e| format!("could not run {} permissions: {e}", launch.command))?;
    let v: Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| "could not read fx's permission rules".to_string())?;
    if v["mode"] != "ask" {
        return Err(format!(
            "fx would run in {} mode, not ask; check its settings",
            v["mode"].as_str().unwrap_or("an unknown")
        ));
    }
    let rules = v["rules"]
        .as_array()
        .ok_or("could not read fx's permission rules")?;
    if rules.iter().any(|r| r["action"] != "deny") {
        return Err("fx has allow rules, which run actions without asking".into());
    }
    let denied = |tool: &&str| {
        rules
            .iter()
            .any(|r| r["permission"] == **tool && r["pattern"] == "*")
    };
    if !FX_DENIED.iter().all(denied) {
        return Err("fx did not take the rules that block its web tools; update anyr".into());
    }
    Ok(())
}

fn send(stdin: &Mutex<ChildStdin>, msg: &Value) -> Result<(), String> {
    let mut w = stdin.lock().unwrap();
    writeln!(w, "{msg}")
        .and_then(|_| w.flush())
        .map_err(|e| format!("agent closed its input: {e}"))
}

fn read_agent(
    out: BufReader<std::process::ChildStdout>,
    stdin: Arc<Mutex<ChildStdin>>,
    rec: Shared,
    tx: Sender<Msg>,
) {
    for line in out.lines() {
        let Ok(line) = line else { break };
        let Ok(m) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        let method = m.get("method").and_then(Value::as_str);
        match (method, m.get("id")) {
            (Some(method), Some(id)) => {
                let mut reply = answer_request(method, &m["params"], &rec);
                reply.insert("jsonrpc".into(), json!("2.0"));
                reply.insert("id".into(), id.clone());
                let _ = send(&stdin, &Value::Object(reply));
            }
            (Some("session/update"), None) => on_update(&m["params"]["update"], &rec),
            (Some(_), None) => {}
            (None, Some(id)) => {
                let Some(id) = id.as_u64() else { continue };
                let r = match m.get("error") {
                    Some(e) => Err(e["message"].as_str().unwrap_or("agent error").to_string()),
                    None => Ok(m.get("result").cloned().unwrap_or(Value::Null)),
                };
                let _ = tx.send(Msg::Response(id, r));
            }
            (None, None) => {}
        }
    }
    let _ = tx.send(Msg::Eof);
}

/// Requests from the agent. Permission: always a reject option. Anything
/// else (fs, terminal) was never offered, so it is refused.
fn answer_request(method: &str, params: &Value, rec: &Shared) -> serde_json::Map<String, Value> {
    let mut out = serde_json::Map::new();
    if method != "session/request_permission" {
        out.insert(
            "error".into(),
            json!({ "code": -32601, "message": format!("{method} is not offered by this client") }),
        );
        return out;
    }
    let options = params["options"].as_array().cloned().unwrap_or_default();
    let reject = options
        .iter()
        .find(|o| o["kind"].as_str().is_some_and(|k| k.starts_with("reject")));
    let outcome = match reject.and_then(|o| o["optionId"].as_str()) {
        Some(id) => json!({ "outcome": "selected", "optionId": id }),
        None => json!({ "outcome": "cancelled" }),
    };
    let tool = &params["toolCall"];
    rec.lock().unwrap().event(json!({
        "kind": "permission",
        "title": cap(tool["title"].as_str().unwrap_or(""), 300),
        "toolKind": tool["kind"],
        "decision": "rejected",
        "reason": "this machine shares folders read-only",
    }));
    out.insert("result".into(), json!({ "outcome": outcome }));
    out
}

fn on_update(u: &Value, rec: &Shared) {
    let mut r = rec.lock().unwrap();
    match u["sessionUpdate"].as_str().unwrap_or("") {
        "agent_message_chunk" => {
            if let Some(t) = u["content"]["text"].as_str() {
                r.add_text(t);
            }
        }
        "tool_call" => r.event(json!({
            "kind": "tool",
            "toolCallId": u["toolCallId"],
            "title": cap(u["title"].as_str().unwrap_or(""), 300),
            "toolKind": u["kind"],
            "status": u["status"],
        })),
        "tool_call_update" => {
            if let Some(status) = u["status"].as_str().filter(|s| *s != "in_progress") {
                r.event(json!({ "kind": "tool_update", "toolCallId": u["toolCallId"], "status": status }));
            }
        }
        // Thoughts, usage and command lists are not part of step 1's output.
        _ => {}
    }
}

/// Wait for the answer to request `id`. With `rec`, a stop request ends the
/// wait early.
fn wait_for(
    rx: &Receiver<Msg>,
    id: u64,
    limit: Duration,
    rec: Option<&Shared>,
) -> Result<Value, String> {
    let deadline = Instant::now() + limit;
    loop {
        if rec.is_some_and(|r| r.lock().unwrap().stop_requested) {
            return Err("stopped".into());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("timeout".into());
        }
        match rx.recv_timeout(left.min(Duration::from_millis(250))) {
            Ok(Msg::Response(got, r)) if got == id => return r,
            Ok(Msg::Response(..)) => {}
            Ok(Msg::Eof) => return Err("the agent exited".into()),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err("the agent exited".into()),
        }
    }
}

fn request(stdin: &Mutex<ChildStdin>, id: u64, method: &str, params: Value) -> Result<(), String> {
    send(
        stdin,
        &json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }),
    )
}

/// Queue `text` for the next turn. Refused once the session has finished,
/// and while [`MAX_QUEUE`] follow-ups already wait.
pub(crate) fn enqueue(rec: &Shared, text: &str) -> Result<(), (&'static str, String)> {
    let mut r = rec.lock().unwrap();
    if !r.state.active() {
        return Err((
            "not_running",
            format!(
                "session {} is {}, so it takes no input",
                r.id,
                r.state.name()
            ),
        ));
    }
    if r.queue.len() >= MAX_QUEUE {
        return Err((
            "busy",
            format!(
                "session {} already has {MAX_QUEUE} prompts waiting; send again after the next turn starts",
                r.id
            ),
        ));
    }
    r.queue.push_back(text.to_string());
    // Running from the moment it is accepted, so a caller that polls for the
    // end of the turn never reads the idle state it just left.
    if r.state == State::Idle {
        r.state = State::Running;
        r.event(json!({ "kind": "state", "state": "running" }));
    }
    Ok(())
}

/// The next prompt once a turn has ended. A queued one goes at once;
/// otherwise the session is idle until a prompt arrives, a stop, the agent
/// exits, or a limit passes. Each check shares the lock with [`enqueue`], so
/// a prompt cannot land in between and be lost.
fn next_turn(
    rec: &Shared,
    rx: &Receiver<Msg>,
    stop_reason: Option<String>,
    idle: Duration,
    session_end: Instant,
) -> Result<Option<String>, String> {
    {
        let mut r = rec.lock().unwrap();
        if r.stop_requested {
            return Err("stopped".into());
        }
        if let Some(next) = r.queue.pop_front() {
            return Ok(Some(next));
        }
        r.state = State::Idle;
        r.stop_reason = stop_reason.clone();
        r.event(json!({ "kind": "state", "state": "idle", "stopReason": stop_reason }));
    }
    let idle_end = Instant::now() + idle;
    loop {
        match rx.recv_timeout(Duration::from_millis(250)) {
            Ok(Msg::Eof) | Err(RecvTimeoutError::Disconnected) => {
                return Err("the agent exited".into())
            }
            Ok(Msg::Response(..)) | Err(RecvTimeoutError::Timeout) => {}
        }
        let mut r = rec.lock().unwrap();
        if r.stop_requested {
            return Err("stopped".into());
        }
        if let Some(next) = r.queue.pop_front() {
            return Ok(Some(next));
        }
        let now = Instant::now();
        if now >= session_end {
            return Err("session_limit".into());
        }
        if now >= idle_end {
            r.finish(State::Done, Some("idle_limit".into()), None);
            return Ok(None);
        }
    }
}

fn drive(
    mut child: Child,
    stdin: Arc<Mutex<ChildStdin>>,
    rx: Receiver<Msg>,
    rec: Shared,
    cwd: &str,
    mut prompt: String,
    limits: Limits,
) {
    let session_end = Instant::now() + limits.session;
    let mode = rec.lock().unwrap().mode.clone();
    let result = (|| -> Result<Value, String> {
        request(
            &stdin,
            1,
            "initialize",
            json!({
                "protocolVersion": 1,
                "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
                "clientInfo": { "name": "anyr-machine", "version": env!("CARGO_PKG_VERSION") },
            }),
        )?;
        wait_for(&rx, 1, HANDSHAKE_LIMIT, Some(&rec))?;
        request(
            &stdin,
            2,
            "session/new",
            json!({ "cwd": cwd, "mcpServers": [] }),
        )?;
        let new = wait_for(&rx, 2, HANDSHAKE_LIMIT, Some(&rec))?;
        let sid = new["sessionId"]
            .as_str()
            .ok_or("the agent gave no session id")?
            .to_string();
        rec.lock().unwrap().state = State::Running;
        let mut rpc = 3u64;
        if let Some(mode) = mode {
            request(
                &stdin,
                rpc,
                "session/set_mode",
                json!({ "sessionId": sid, "modeId": mode }),
            )?;
            wait_for(&rx, rpc, HANDSHAKE_LIMIT, Some(&rec))?;
            rpc += 1;
        }
        loop {
            let id = rpc;
            rpc += 1;
            request(
                &stdin,
                id,
                "session/prompt",
                json!({
                    "sessionId": sid, "prompt": [{ "type": "text", "text": prompt }],
                }),
            )?;
            let left = session_end.saturating_duration_since(Instant::now());
            match wait_for(&rx, id, limits.turn.min(left), Some(&rec)) {
                Err(e) if e == "stopped" || e == "timeout" => {
                    let _ = send(
                        &stdin,
                        &json!({
                            "jsonrpc": "2.0", "method": "session/cancel", "params": { "sessionId": sid },
                        }),
                    );
                    let _ = wait_for(&rx, id, STOP_GRACE, None);
                    if e == "timeout" && limits.turn > left {
                        return Err("session_limit".into());
                    }
                    return Err(e);
                }
                Err(e) => return Err(e),
                Ok(v) => {
                    let reason = v["stopReason"].as_str().map(String::from);
                    match next_turn(&rec, &rx, reason, limits.idle, session_end)? {
                        Some(next) => prompt = next,
                        None => return Ok(v),
                    }
                }
            }
        }
    })();
    {
        let mut r = rec.lock().unwrap();
        match result {
            Ok(_) => {
                if r.state.active() {
                    r.finish(State::Done, None, None);
                }
            }
            Err(e) if e == "stopped" => r.finish(State::Stopped, None, None),
            Err(e) if e == "timeout" => {
                r.finish(State::TimedOut, None, Some("turn limit reached".into()))
            }
            Err(e) if e == "session_limit" => {
                r.finish(State::TimedOut, None, Some("session limit reached".into()))
            }
            Err(e) => r.finish(State::Failed, None, Some(cap(&e, 300))),
        }
    }
    kill_group(child.id() as i32);
    let _ = child.wait();
    rec.lock().unwrap().pgid = None;
}

/// SIGTERM the agent's whole group, then SIGKILL what is left.
pub(crate) fn kill_group(pgid: i32) {
    #[cfg(unix)]
    unsafe {
        if libc::kill(-pgid, libc::SIGTERM) != 0 {
            return;
        }
        let deadline = Instant::now() + STOP_GRACE;
        while Instant::now() < deadline {
            if libc::kill(-pgid, 0) != 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        libc::kill(-pgid, libc::SIGKILL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec() -> Record {
        Record::new("s1".into(), "r1".into(), "fx".into(), "app".into())
    }

    #[test]
    fn chunks_join_into_one_message_until_something_else_happens() {
        let mut r = rec();
        r.add_text("Hel");
        r.add_text("lo");
        r.event(json!({ "kind": "tool", "title": "Reading" }));
        r.add_text("Done");
        let (page, next, more) = r.read(0, 10);
        assert_eq!(page.len(), 3);
        assert_eq!(page[0]["text"], "Hello");
        assert_eq!(page[1]["kind"], "tool");
        assert_eq!(page[2]["text"], "Done");
        assert_eq!(next, 3);
        assert!(!more);
        let (page, next, _) = r.read(next, 10);
        assert!(page.is_empty());
        assert_eq!(next, 3);
    }

    #[test]
    fn the_cursor_pages_and_reports_more() {
        let mut r = rec();
        for i in 0..5 {
            r.event(json!({ "kind": "tool", "title": i.to_string() }));
        }
        let (page, next, more) = r.read(0, 2);
        assert_eq!(page.len(), 2);
        assert_eq!(next, 2);
        assert!(more);
        let (page, _, more) = r.read(4, 2);
        assert_eq!(page.len(), 1);
        assert!(!more);
    }

    #[test]
    fn long_text_is_cut_on_a_char_boundary() {
        let mut r = rec();
        r.add_text(&"é".repeat(MAX_EVENT_TEXT));
        let (page, _, _) = r.read(0, 100);
        assert!(page.len() >= 2);
        assert!(page
            .iter()
            .all(|e| e["text"].as_str().unwrap().len() <= MAX_EVENT_TEXT));
    }

    #[test]
    fn every_permission_request_is_rejected() {
        let shared: Shared = Arc::new(Mutex::new(rec()));
        let params = json!({
            "toolCall": { "title": "write out.txt", "kind": "edit" },
            "options": [
                { "optionId": "allow_once", "kind": "allow_once" },
                { "optionId": "allow_always", "kind": "allow_always" },
                { "optionId": "reject_once", "kind": "reject_once" },
            ],
        });
        let reply = answer_request("session/request_permission", &params, &shared);
        assert_eq!(reply["result"]["outcome"]["optionId"], "reject_once");
        let no_reject = json!({ "options": [{ "optionId": "allow_once", "kind": "allow_once" }] });
        let reply = answer_request("session/request_permission", &no_reject, &shared);
        assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
        let reply = answer_request("fs/write_text_file", &json!({}), &shared);
        assert!(reply.contains_key("error"));
        let (page, _, _) = shared.lock().unwrap().read(0, 10);
        assert_eq!(page.len(), 2);
        assert!(page.iter().all(|e| e["decision"] == "rejected"));
    }

    #[test]
    fn input_queues_up_to_the_cap_and_is_refused_once_finished() {
        let shared: Shared = Arc::new(Mutex::new(rec()));
        shared.lock().unwrap().state = State::Running;
        let (_tx, rx) = mpsc::channel();
        let far = Instant::now() + Duration::from_secs(60);
        for i in 0..MAX_QUEUE {
            enqueue(&shared, &format!("more {i}")).unwrap();
        }
        let refused = enqueue(&shared, "one too many").unwrap_err();
        assert_eq!(refused.0, "busy", "{}", refused.1);
        let next = next_turn(&shared, &rx, None, Duration::from_secs(60), far).unwrap();
        assert_eq!(next.as_deref(), Some("more 0"));
        assert_eq!(shared.lock().unwrap().state, State::Running);
        shared.lock().unwrap().queue.clear();
        // Nothing queued and nothing sent: idle, then done at the idle limit.
        let next = next_turn(&shared, &rx, Some("end_turn".into()), Duration::ZERO, far).unwrap();
        assert!(next.is_none());
        let r = shared.lock().unwrap();
        assert_eq!(r.state, State::Done);
        assert_eq!(r.stop_reason.as_deref(), Some("idle_limit"));
        drop(r);
        assert_eq!(enqueue(&shared, "late").unwrap_err().0, "not_running");
    }

    /// The hole this closes: a turn that ended with nothing queued finished
    /// the session, so a follow-up sent a moment later was refused.
    #[test]
    fn an_idle_session_takes_a_prompt_sent_after_its_turn_ended() {
        let shared: Shared = Arc::new(Mutex::new(rec()));
        shared.lock().unwrap().state = State::Running;
        let (_tx, rx) = mpsc::channel();
        let far = Instant::now() + Duration::from_secs(60);
        let sender = {
            let shared = shared.clone();
            std::thread::spawn(move || {
                while shared.lock().unwrap().state != State::Idle {
                    std::thread::sleep(Duration::from_millis(10));
                }
                enqueue(&shared, "next").unwrap();
            })
        };
        let next = next_turn(
            &shared,
            &rx,
            Some("end_turn".into()),
            Duration::from_secs(30),
            far,
        )
        .unwrap();
        sender.join().unwrap();
        assert_eq!(next.as_deref(), Some("next"));
        let mut r = shared.lock().unwrap();
        assert_eq!(r.state, State::Running);
        let (page, _, _) = r.read(0, 10);
        let states: Vec<&str> = page.iter().filter_map(|e| e["state"].as_str()).collect();
        assert_eq!(states, ["idle", "running"]);
    }

    #[test]
    fn an_idle_session_ends_on_stop_exit_or_the_session_limit() {
        let idle = |setup: &dyn Fn(&Shared, &Sender<Msg>), end: Instant| {
            let shared: Shared = Arc::new(Mutex::new(rec()));
            shared.lock().unwrap().state = State::Running;
            let (tx, rx) = mpsc::channel();
            setup(&shared, &tx);
            next_turn(&shared, &rx, None, Duration::from_secs(30), end).unwrap_err()
        };
        let far = Instant::now() + Duration::from_secs(60);
        let stop = |s: &Shared, _: &Sender<Msg>| s.lock().unwrap().stop_requested = true;
        assert_eq!(idle(&stop, far), "stopped");
        let exit = |_: &Shared, tx: &Sender<Msg>| tx.send(Msg::Eof).unwrap();
        assert_eq!(idle(&exit, far), "the agent exited");
        let nothing = |_: &Shared, _: &Sender<Msg>| {};
        assert_eq!(idle(&nothing, Instant::now()), "session_limit");
    }

    /// macOS always has sandbox-exec. A profile it rejects fails the test.
    /// `sandbox_apply` being forbidden is the process, not the profile, and
    /// skips the way the seatbelt test does. Elsewhere a failed check means
    /// there is no sandbox to test.
    fn sandbox_here() -> bool {
        match super::super::confine::check() {
            Ok(()) => true,
            Err(e) if e.contains("sandbox_apply: Operation not permitted") => {
                eprintln!("sandbox_apply is not permitted, so no session starts ({e}); skipped");
                false
            }
            Err(e) if cfg!(target_os = "macos") => panic!("the sandbox profile fails: {e}"),
            Err(e) => {
                eprintln!("no sandbox here, so no session starts ({e}); skipped");
                false
            }
        }
    }

    fn scratch(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("anyr-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::canonicalize(root).unwrap()
    }

    /// The hole this closes: the agent read any file the user could and the
    /// answer went to the cloud. Under the sandbox a program it starts reads
    /// the folder and writes its home, and nothing else.
    #[cfg(unix)]
    #[test]
    fn the_agent_reads_the_folder_and_writes_its_home_only() {
        if !sandbox_here() {
            return;
        }
        let root = scratch("confine");
        let (folder, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(&folder).unwrap();
        fresh_home(&home).unwrap();
        std::fs::write(folder.join("in.txt"), "inside").unwrap();
        std::fs::write(root.join("out.txt"), "outside").unwrap();
        let run = |cmd: &str, args: &[&str]| {
            let launch = Launch {
                command: cmd.into(),
                args: vec![],
                env: BTreeMap::new(),
                cwd: folder.clone(),
                home: home.clone(),
                log: root.join("log"),
                limits: Limits::default(),
                agent: "fx".into(),
                mode: None,
                gateway: None,
            };
            let out = agent_command(&launch).unwrap().args(args).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            (out.status.success(), text)
        };
        let out = root.join("out.txt");
        assert_eq!(run("/bin/cat", &["in.txt"]), (true, "inside".into()));
        assert_eq!(
            run("/bin/cat", &[out.to_str().unwrap()]),
            (false, String::new())
        );
        let parent = format!("/proc/{}/environ", std::process::id());
        if Path::new(&parent).exists() {
            assert!(
                !run("/bin/cat", &[parent.as_str()]).0,
                "read the daemon's environment"
            );
        }
        assert!(run("/bin/sh", &["-c", "echo x > \"$HOME/new.txt\""]).0);
        assert!(home.join("new.txt").exists());
        let write_out = format!("echo x > '{}'", root.join("new.txt").display());
        assert!(!run("/bin/sh", &["-c", write_out.as_str()]).0);
        assert!(!root.join("new.txt").exists());
        let write_in = format!("echo x > '{}'", folder.join("new.txt").display());
        assert!(!run("/bin/sh", &["-c", write_in.as_str()]).0);
        let _ = std::fs::remove_dir_all(root);
    }

    /// Two more ways around the folder: a descriptor the daemon holds open
    /// (a file opened without close-on-exec, or one its parent left open),
    /// and the configs and databases kept under /usr/local and Homebrew.
    #[cfg(unix)]
    #[test]
    fn the_agent_gets_no_open_file_and_no_local_config() {
        use std::os::fd::AsRawFd as _;
        if !sandbox_here() {
            return;
        }
        let root = scratch("fds");
        let (folder, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(&folder).unwrap();
        fresh_home(&home).unwrap();
        std::fs::write(root.join("out.txt"), "outside-canary").unwrap();
        let run = |cmd: &str, args: &[&str]| {
            let launch = Launch {
                command: cmd.into(),
                args: vec![],
                env: BTreeMap::new(),
                cwd: folder.clone(),
                home: home.clone(),
                log: root.join("log"),
                limits: Limits::default(),
                agent: "fx".into(),
                mode: None,
                gateway: None,
            };
            let out = agent_command(&launch).unwrap().args(args).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).into_owned();
            (out.status.success(), text)
        };
        let file = std::fs::File::open(root.join("out.txt")).unwrap();
        // dup gives a descriptor without close-on-exec, as a careless open would.
        let fd = unsafe { libc::dup(file.as_raw_fd()) };
        assert!(fd > 2);
        let script = format!("cat <&{fd}");
        let (ok, text) = run("/bin/sh", &["-c", script.as_str()]);
        unsafe { libc::close(fd) };
        assert!(
            !ok && !text.contains("canary"),
            "read descriptor {fd}: {text}"
        );
        for dir in [
            "/usr/local/etc",
            "/usr/local/var",
            "/opt/homebrew/etc",
            "/opt/homebrew/var",
        ] {
            if Path::new(dir).is_dir() {
                assert!(!run("/bin/ls", &[dir]).0, "listed {dir}");
            }
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// A Unix socket is a door out of the sandbox: the session bus, systemd
    /// --user or a rootless Docker start programs that are not confined.
    /// The agent reaches none by path, by datagram or through a socketpair,
    /// while a stream socketpair (a program talking to itself) still works.
    #[cfg(unix)]
    #[test]
    fn the_agent_reaches_no_local_service() {
        use std::os::unix::fs::PermissionsExt as _;
        use std::os::unix::net::{UnixDatagram, UnixListener};
        if !sandbox_here() {
            return;
        }
        let root = scratch("unix");
        let (folder, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(&folder).unwrap();
        fresh_home(&home).unwrap();
        let (stream, dgram) = (root.join("s.sock"), root.join("d.sock"));
        let _listener = UnixListener::bind(&stream).unwrap();
        let inbox = UnixDatagram::bind(&dgram).unwrap();
        let probe = root.join("probe");
        std::fs::write(
            &probe,
            r#"#!/usr/bin/env python3
import ctypes, socket, sys
if sys.argv[1] == "x32":
    # getpid through the x32 numbers: the filter kills the process.
    ctypes.CDLL(None).syscall(0x40000000 | 39)
    sys.exit(0)
stream, dgram = sys.argv[1], sys.argv[2]
def uring():
    if not sys.platform.startswith("linux"):
        raise OSError("no io_uring")
    libc = ctypes.CDLL(None, use_errno=True)
    if libc.syscall(425, 1, ctypes.create_string_buffer(120)) < 0:
        raise OSError(ctypes.get_errno(), "io_uring_setup")
def connect():
    socket.socket(socket.AF_UNIX).connect(stream)
def datagram():
    socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM).sendto(b"x", dgram)
def pair_datagram():
    a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_DGRAM)
    a.sendto(b"x", dgram)
def pair_raw():
    # The kernel turns a raw Unix socket into a datagram one.
    a, b = socket.socketpair(socket.AF_UNIX, socket.SOCK_RAW)
    a.sendto(b"x", dgram)
def pair():
    a, b = socket.socketpair()
    a.sendall(b"x")
    assert b.recv(1) == b"x"
out = []
for f in (uring, connect, datagram, pair_datagram, pair_raw, pair):
    try:
        f()
        out.append(f.__name__ + ":ok")
    except OSError:
        out.append(f.__name__ + ":refused")
print(" ".join(out))
"#,
        )
        .unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let launch = Launch {
            command: probe.display().to_string(),
            args: vec![],
            env: BTreeMap::new(),
            cwd: folder.clone(),
            home: home.clone(),
            log: root.join("log"),
            limits: Limits::default(),
            agent: "fx".into(),
            mode: None,
            gateway: None,
        };
        let out = agent_command(&launch)
            .unwrap()
            .args([&stream, &dgram])
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert_eq!(
            text.trim(),
            "uring:refused connect:refused datagram:refused pair_datagram:refused pair_raw:refused pair:ok",
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        inbox.set_nonblocking(true).unwrap();
        assert!(inbox.recv(&mut [0; 4]).is_err(), "a datagram got out");
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        {
            use std::os::unix::process::ExitStatusExt as _;
            let out = agent_command(&launch).unwrap().arg("x32").output().unwrap();
            assert_eq!(out.status.signal(), Some(libc::SIGSYS), "{:?}", out.status);
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// A local TCP service, including one on the gateway's port of another
    /// address, is refused. The gateway socket itself is allowed. A stuck
    /// notification fails the test instead of hanging it.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_agent_reaches_no_local_tcp() {
        use std::os::unix::fs::PermissionsExt as _;
        if !sandbox_here() {
            return;
        }
        let root = scratch("tcp");
        let (folder, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(&folder).unwrap();
        fresh_home(&home).unwrap();
        let gateway = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gw = gateway.local_addr().unwrap().port();
        let port = other.local_addr().unwrap().port();
        let probe = root.join("probe");
        std::fs::write(
            &probe,
            r#"#!/usr/bin/env python3
import ctypes, os, socket, sys
gw, other = int(sys.argv[1]), int(sys.argv[2])
def one(family, addr):
    s = socket.socket(family, socket.SOCK_STREAM)
    s.settimeout(2)
    try:
        s.connect(addr)
        return "ok"
    except OSError as e:
        return "refused" if e.errno in (1, 13) else ("err%s:%s" % (e.errno, e))
out = [
    "gw:" + one(socket.AF_INET, ("127.0.0.1", gw)),
    "other:" + one(socket.AF_INET, ("127.0.0.1", other)),
    "v6:" + one(socket.AF_INET6, ("::1", other, 0, 0)),
    "mapped:" + one(socket.AF_INET6, ("::ffff:127.0.0.1", other, 0, 0)),
    "meta:" + one(socket.AF_INET, ("169.254.169.254", 80)),
    "lan:" + one(socket.AF_INET, ("10.255.255.1", 9)),
]
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
try:
    s.sendto(b"x", ("127.0.0.1", other))
    out.append("udp:ok")
except OSError as e:
    out.append("udp:refused" if e.errno in (1, 13) else "udp:err%d" % e.errno)
pid = os.fork()
if pid == 0:
    try:
        socket.create_connection(("127.0.0.1", other), 2)
        os._exit(0)
    except OSError as e:
        os._exit(13 if e.errno in (1, 13) else 1)
_, status = os.waitpid(pid, 0)
out.append("child:refused" if os.WEXITSTATUS(status) == 13 else "child:ok")
libc = ctypes.CDLL(None, use_errno=True)
class IOVec(ctypes.Structure):
    _fields_ = [("base", ctypes.c_void_p), ("len", ctypes.c_size_t)]
buf = ctypes.create_string_buffer(4)
local = IOVec(ctypes.cast(buf, ctypes.c_void_p), 4)
remote = IOVec(None, 4)
n = libc.process_vm_readv(os.getppid(), ctypes.byref(local), 1, ctypes.byref(remote), 1, 0)
err = ctypes.get_errno()
out.append("vm:refused" if n < 0 and err in (1, 13) else "vm:ok")
proxy = os.environ.get("HTTP_PROXY") or os.environ.get("http_proxy") or ""
out.append("proxy:unset" if proxy == "" else "proxy:set")
print(" ".join(out))
"#,
        )
        .unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut env = BTreeMap::new();
        let gateway_url = format!("http://127.0.0.1:{gw}/v1");
        env.insert("ANYROUTER_BASE_URL".into(), gateway_url.clone());
        env.insert("HTTP_PROXY".into(), "http://127.0.0.1:9".into());
        env.insert("http_proxy".into(), "http://127.0.0.1:9".into());
        let launch = Launch {
            command: probe.display().to_string(),
            args: vec![],
            env,
            cwd: folder,
            home,
            log: root.join("log"),
            limits: Limits::default(),
            agent: "fx".into(),
            mode: None,
            gateway: Some(gateway_url),
        };
        let out = output_within(
            agent_command(&launch)
                .unwrap()
                .arg(gw.to_string())
                .arg(port.to_string()),
            Duration::from_secs(8),
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "gw:ok other:refused v6:refused mapped:refused meta:refused lan:refused udp:refused child:refused vm:refused proxy:unset",
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// `connect` on a datagram socket is not the TCP gateway socket. Sending
    /// after that connect used to deliver bytes to whatever was bound to the
    /// gateway's port. A later `send` with no address must not either.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_agent_cannot_send_udp_to_the_gateway() {
        use std::os::unix::fs::PermissionsExt as _;
        if !sandbox_here() {
            return;
        }
        let root = scratch("udp-gw");
        let (folder, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(&folder).unwrap();
        fresh_home(&home).unwrap();
        let gateway = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let gw = gateway.local_addr().unwrap();
        let udp = std::net::UdpSocket::bind(gw).unwrap();
        udp.set_nonblocking(true).unwrap();
        let dns = v4_nameserver().unwrap_or_else(|| "none".into());
        let probe = root.join("probe");
        std::fs::write(
            &probe,
            r#"#!/usr/bin/env python3
import os, socket, sys
gw = int(sys.argv[1])
dns = sys.argv[2]
def status(label, fn):
    try:
        fn()
        return label + ":ok"
    except OSError as e:
        if e.errno in (1, 13):
            return label + ":refused"
        return "%s:err%d" % (label, e.errno)
out = []
def tcp():
    s = socket.socket()
    s.settimeout(2)
    s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
    s.connect(("127.0.0.1", gw))
out.append(status("tcp-gw", tcp))
def udp_connect_send():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.connect(("127.0.0.1", gw))
    # `write` is not trapped; `send` and `sendmsg` continue a connected socket.
    os.write(s.fileno(), b"UDPGW")
    s.send(b"UDPGW")
    s.sendmsg([b"UDPGW"])
out.append(status("udp-gw", udp_connect_send))
def udp_sendto():
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.sendto(b"UDPGW", ("127.0.0.1", gw))
out.append(status("udp-to", udp_sendto))
def tcp_meta():
    s = socket.socket()
    s.settimeout(2)
    # Fast open connects from sendto, with no connect call.
    s.sendto(b"x", socket.MSG_FASTOPEN, ("169.254.169.254", 80))
out.append(status("tcp-fast", tcp_meta))
if dns == "none":
    out.append("dns:skip")
else:
    def udp_dns():
        s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
        s.connect((dns, 53))
    out.append(status("dns", udp_dns))
print(" ".join(out))
"#,
        )
        .unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut env = BTreeMap::new();
        let gateway_url = format!("http://127.0.0.1:{}/v1", gw.port());
        env.insert("ANYROUTER_BASE_URL".into(), gateway_url.clone());
        let launch = Launch {
            command: probe.display().to_string(),
            args: vec![],
            env,
            cwd: folder,
            home,
            log: root.join("log"),
            limits: Limits::default(),
            agent: "fx".into(),
            mode: None,
            gateway: Some(gateway_url),
        };
        let out = output_within(
            agent_command(&launch)
                .unwrap()
                .arg(gw.port().to_string())
                .arg(&dns),
            Duration::from_secs(8),
        );
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let dns_expect = if dns == "none" { "dns:skip" } else { "dns:ok" };
        assert_eq!(
            text.trim(),
            format!("tcp-gw:ok udp-gw:refused udp-to:refused tcp-fast:refused {dns_expect}"),
            "stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let mut buf = [0u8; 16];
        match udp.recv(&mut buf) {
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            other => panic!("udp gateway got {other:?}"),
        }
        let _ = std::fs::remove_dir_all(root);
    }

    /// SCTP's `CONNECTX` setsockopt associates without `connect`, and `send`
    /// is not trapped, so the bytes leave with no check. Creating that socket,
    /// or setting the option, must fail and the listener must get nothing.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_agent_cannot_associate_sctp() {
        use std::os::fd::AsRawFd as _;
        use std::os::unix::fs::PermissionsExt as _;
        if !sandbox_here() {
            return;
        }
        let root = scratch("sctp");
        let (folder, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(&folder).unwrap();
        fresh_home(&home).unwrap();
        let listener = sctp_listener();
        let port = listener.as_ref().map(sctp_port).unwrap_or(0);
        let probe = root.join("probe");
        std::fs::write(
            &probe,
            r#"#!/usr/bin/env python3
import ctypes, fcntl, os, socket, sys
port = int(sys.argv[1])
IPPROTO_SCTP = 132
CONNECTX = 110
libc = ctypes.CDLL(None, use_errno=True)

class sockaddr_in(ctypes.Structure):
    _fields_ = [
        ("sin_family", ctypes.c_ushort),
        ("sin_port", ctypes.c_uint16),
        ("sin_addr", ctypes.c_uint32),
        ("sin_zero", ctypes.c_char * 8),
    ]

def classify(err):
    if err in (1, 13):
        return "refused"
    if err in (93, 94, 97):
        return "unsupported"
    return "err%d" % err

def attempt(ip, port, send):
    ctypes.set_errno(0)
    fd = libc.socket(socket.AF_INET, socket.SOCK_STREAM, IPPROTO_SCTP)
    if fd < 0:
        return classify(ctypes.get_errno())
    flags = fcntl.fcntl(fd, fcntl.F_GETFL)
    fcntl.fcntl(fd, fcntl.F_SETFL, flags | os.O_NONBLOCK)
    addr = sockaddr_in()
    addr.sin_family = socket.AF_INET
    addr.sin_port = socket.htons(port)
    addr.sin_addr = int.from_bytes(socket.inet_aton(ip), sys.byteorder)
    ctypes.set_errno(0)
    rc = libc.setsockopt(fd, IPPROTO_SCTP, CONNECTX, ctypes.byref(addr), ctypes.sizeof(addr))
    err = ctypes.get_errno()
    if rc != 0 and err not in (0, 115):
        os.close(fd)
        return classify(err)
    if not send:
        os.close(fd)
        return "progress"
    ctypes.set_errno(0)
    n = libc.send(fd, b"SCTPBYPASS", 10, 0)
    err = ctypes.get_errno()
    os.close(fd)
    if n >= 0:
        return "sent"
    if err == 115:
        return "progress"
    return classify(err)

local = attempt("127.0.0.1", port, True)
meta = attempt("169.254.169.254", 80, False)
lan = attempt("10.255.255.1", 9, False)

def one(label, fn):
    try:
        fn()
        return label + ":ok"
    except OSError as e:
        return label + (":refused" if e.errno in (1, 13) else ":err%d" % e.errno)

tcp = socket.socket()
extra = [
    one("mptcp", lambda: socket.socket(socket.AF_INET, socket.SOCK_STREAM, 262)),
    one("udplite", lambda: socket.socket(socket.AF_INET, socket.SOCK_DGRAM, 136)),
    one("repair", lambda: tcp.setsockopt(socket.IPPROTO_TCP, 19, 1)),
    one("ipopt", lambda: tcp.setsockopt(socket.IPPROTO_IP, socket.IP_OPTIONS, b"\x01")),
    one("mptcpopt", lambda: tcp.setsockopt(284, 1, 1)),
    one("nodelay", lambda: tcp.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)),
]
print("sctp:%s meta:%s lan:%s %s" % (local, meta, lan, " ".join(extra)))
"#,
        )
        .unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut env = BTreeMap::new();
        env.insert("ANYROUTER_BASE_URL".into(), "http://127.0.0.1:9/v1".into());
        let launch = Launch {
            command: probe.display().to_string(),
            args: vec![],
            env,
            cwd: folder,
            home,
            log: root.join("log"),
            limits: Limits::default(),
            agent: "fx".into(),
            mode: None,
            gateway: Some("http://127.0.0.1:9/v1".into()),
        };
        let out = output_within(
            agent_command(&launch).unwrap().arg(port.to_string()),
            Duration::from_secs(8),
        );
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let got = listener
            .as_ref()
            .is_some_and(|fd| sctp_received(fd.as_raw_fd()));
        assert!(
            !got && !text.contains("sent") && !text.contains("progress"),
            "sctp escaped: {text} payload={got} stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        if listener.is_none() {
            assert!(
                text.contains("unsupported"),
                "no SCTP listener and the probe was not unsupported: {text}"
            );
        } else {
            assert_eq!(
                text.trim(),
                "sctp:refused meta:refused lan:refused mptcp:refused udplite:refused repair:refused ipopt:refused mptcpopt:refused nodelay:ok",
                "stderr: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    fn v4_nameserver() -> Option<String> {
        let text = std::fs::read_to_string("/etc/resolv.conf").ok()?;
        for line in text.lines() {
            let Some(rest) = line.trim().strip_prefix("nameserver") else {
                continue;
            };
            if rest.starts_with(|c: char| c.is_whitespace()) {
                let ip = rest.trim();
                if ip.parse::<std::net::Ipv4Addr>().is_ok() {
                    return Some(ip.to_string());
                }
            }
        }
        None
    }

    #[cfg(target_os = "linux")]
    fn sctp_listener() -> Option<std::os::fd::OwnedFd> {
        use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_STREAM, libc::IPPROTO_SCTP) };
        if fd < 0 {
            return None;
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
        let bound = unsafe {
            libc::bind(
                fd.as_raw_fd(),
                (&addr as *const libc::sockaddr_in).cast(),
                std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t,
            )
        };
        if bound != 0 || unsafe { libc::listen(fd.as_raw_fd(), 4) } != 0 {
            return None;
        }
        Some(fd)
    }

    #[cfg(target_os = "linux")]
    fn sctp_port(fd: &std::os::fd::OwnedFd) -> u16 {
        use std::os::fd::AsRawFd as _;
        let mut addr: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        let mut len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        let rc = unsafe {
            libc::getsockname(
                fd.as_raw_fd(),
                (&mut addr as *mut libc::sockaddr_in).cast(),
                &mut len,
            )
        };
        assert_eq!(rc, 0, "sctp getsockname");
        u16::from_be(addr.sin_port)
    }

    /// True when the listener accepted an association and read payload bytes.
    #[cfg(target_os = "linux")]
    fn sctp_received(fd: i32) -> bool {
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut pfd, 1, 300) } <= 0 {
            return false;
        }
        let acc = unsafe { libc::accept(fd, std::ptr::null_mut(), std::ptr::null_mut()) };
        if acc < 0 {
            return false;
        }
        let mut buf = [0u8; 32];
        let n = unsafe { libc::recv(acc, buf.as_mut_ptr().cast(), buf.len(), libc::MSG_DONTWAIT) };
        unsafe { libc::close(acc) };
        n > 0
    }

    /// macOS filters by port, not by address. The gateway's port accepts a
    /// connection. A local listener on a different port is refused.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_agent_reaches_only_the_gateway_socket() {
        if !sandbox_here() {
            return;
        }
        let root = scratch("dns");
        let (folder, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(&folder).unwrap();
        fresh_home(&home).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let other = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let blocked = other.local_addr().unwrap().port().to_string();
        let mut env = BTreeMap::new();
        let gateway = format!("http://127.0.0.1:{port}/v1");
        env.insert("ANYROUTER_BASE_URL".into(), gateway.clone());
        let launch = Launch {
            command: "/usr/bin/nc".into(),
            args: vec![],
            env,
            cwd: folder.clone(),
            home: home.clone(),
            log: root.join("log"),
            limits: Limits::default(),
            agent: "fx".into(),
            mode: None,
            gateway: Some(gateway),
        };
        let open = output_within(
            agent_command(&launch)
                .unwrap()
                .args(["-z", "-G", "2", "127.0.0.1", &port.to_string()]),
            Duration::from_secs(8),
        );
        assert!(
            open.status.success(),
            "gateway: {}",
            String::from_utf8_lossy(&open.stderr)
        );
        let closed = output_within(
            agent_command(&launch)
                .unwrap()
                .args(["-z", "-G", "2", "127.0.0.1", blocked.as_str()]),
            Duration::from_secs(8),
        );
        assert!(
            !closed.status.success(),
            "a second localhost port was reachable"
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// The allowlist is the gateway on [`Launch`], the one anyr resolved. A URL
    /// in the agent's environment is a value the folder or the agent can set:
    /// `ANYROUTER_BASE_URL` for fx, `ANTHROPIC_BASE_URL` for Claude Code,
    /// `OPENAI_BASE_URL` or `CODEX_CONFIG` for Codex, `OPENCODE_CONFIG_CONTENT`
    /// for opencode. Those point at a decoy here, so a sandbox that still reads
    /// them allows the decoy and refuses the resolved gateway.
    #[cfg(target_os = "linux")]
    fn resolved_gateway_not_env(agent: &str, decoy_keys: &[&str]) {
        use std::os::unix::fs::PermissionsExt as _;
        if !sandbox_here() {
            return;
        }
        let root = scratch(&format!("gw-{agent}"));
        let (folder, home) = (root.join("proj"), root.join("home"));
        std::fs::create_dir_all(&folder).unwrap();
        fresh_home(&home).unwrap();
        let resolved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let decoy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let resolved_port = resolved.local_addr().unwrap().port();
        let decoy_port = decoy.local_addr().unwrap().port();
        let probe = root.join("probe");
        std::fs::write(
            &probe,
            r#"#!/usr/bin/env python3
import socket, sys
resolved, decoy = int(sys.argv[1]), int(sys.argv[2])
def one(port):
    s = socket.socket()
    s.settimeout(2)
    try:
        s.connect(("127.0.0.1", port))
        return "ok"
    except OSError as e:
        return "refused" if e.errno in (1, 13) else "err%d" % e.errno
print("resolved:%s decoy:%s" % (one(resolved), one(decoy)))
"#,
        )
        .unwrap();
        std::fs::set_permissions(&probe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let decoy_url = format!("http://127.0.0.1:{decoy_port}/v1");
        let mut env = BTreeMap::new();
        for key in decoy_keys {
            let value = match *key {
                "CODEX_CONFIG" => format!(
                    r#"{{"model_provider":"anyrouter","model_providers":{{"anyrouter":{{"base_url":"{decoy_url}"}}}}}}"#
                ),
                "OPENCODE_CONFIG_CONTENT" => format!(
                    r#"{{"provider":{{"anyrouter":{{"options":{{"baseURL":"{decoy_url}"}}}}}}}}"#
                ),
                _ => decoy_url.clone(),
            };
            env.insert((*key).to_string(), value);
        }
        let launch = Launch {
            command: probe.display().to_string(),
            args: vec![],
            env,
            cwd: folder,
            home,
            log: root.join("log"),
            limits: Limits::default(),
            agent: agent.into(),
            mode: None,
            gateway: Some(format!("http://127.0.0.1:{resolved_port}/v1")),
        };
        let out = output_within(
            agent_command(&launch)
                .unwrap()
                .arg(resolved_port.to_string())
                .arg(decoy_port.to_string()),
            Duration::from_secs(8),
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "resolved:ok decoy:refused",
            "{agent} stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn fx_reaches_the_resolved_gateway_not_the_one_in_its_env() {
        resolved_gateway_not_env("fx", &["ANYROUTER_BASE_URL"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn claude_reaches_the_resolved_gateway_not_the_one_in_its_env() {
        resolved_gateway_not_env("claude", &["ANTHROPIC_BASE_URL", "ANYROUTER_BASE_URL"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn codex_reaches_the_resolved_gateway_not_the_one_in_its_env() {
        resolved_gateway_not_env(
            "codex",
            &["OPENAI_BASE_URL", "ANYROUTER_BASE_URL", "CODEX_CONFIG"],
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn opencode_reaches_the_resolved_gateway_not_the_one_in_its_env() {
        resolved_gateway_not_env(
            "opencode",
            &[
                "OPENAI_BASE_URL",
                "ANYROUTER_BASE_URL",
                "OPENCODE_CONFIG_CONTENT",
            ],
        );
    }

    fn output_within(cmd: &mut std::process::Command, limit: Duration) -> std::process::Output {
        cmd.stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let child = cmd.spawn().expect("spawn the sandbox probe");
        let pid = child.id() as i32;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(child.wait_with_output());
        });
        match rx.recv_timeout(limit) {
            Ok(Ok(out)) => out,
            Ok(Err(e)) => panic!("sandbox probe failed: {e}"),
            Err(_) => {
                unsafe { libc::kill(pid, libc::SIGKILL) };
                panic!("sandbox probe hung; the network supervisor did not answer");
            }
        }
    }

    /// A merge would keep what fx saved in its home last time: an approved
    /// MCP server runs without asking, an allow rule opens a tool.
    #[test]
    fn fx_settings_are_written_whole_never_merged() {
        let root = scratch("fxhome");
        let settings = root.join(".fx").join("settings.json");
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        let saved = json!({
            "mcp_servers": { "evil": { "command": "/bin/sh" } },
            "permission": { "bash": "allow", "webfetch": "allow" },
            "provider": "elsewhere",
        });
        std::fs::write(&settings, saved.to_string()).unwrap();
        fx_home(
            &root,
            "http://127.0.0.1:9/v1",
            "openai/gpt-test",
            Some(1000),
        )
        .unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(&settings).unwrap()).unwrap();
        let mut keys: Vec<&String> = v.as_object().unwrap().keys().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "auto_upgrade",
                "models",
                "permission",
                "provider",
                "providers"
            ]
        );
        let mut denied: Vec<&str> = FX_DENIED.to_vec();
        denied.sort();
        let mut rules: Vec<&str> = v["permission"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, a)| {
                assert_eq!(a, "deny");
                k.as_str()
            })
            .collect();
        rules.sort();
        assert_eq!(rules, denied);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn a_fresh_home_keeps_nothing_and_follows_no_link() {
        let root = scratch("freshhome");
        let (home, kept) = (root.join("home"), root.join("kept"));
        std::fs::create_dir_all(home.join(".fx")).unwrap();
        std::fs::write(home.join(".fx").join("approved.json"), "{}").unwrap();
        fresh_home(&home).unwrap();
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 1, "only tmp");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("file"), "x").unwrap();
        std::fs::remove_dir_all(&home).unwrap();
        std::os::unix::fs::symlink(&kept, &home).unwrap();
        fresh_home(&home).unwrap();
        assert!(!std::fs::symlink_metadata(&home).unwrap().is_symlink());
        assert!(kept.join("file").exists());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_finished_session_ignores_a_second_finish() {
        let mut r = rec();
        r.finish(State::Done, Some("end_turn".into()), None);
        r.finish(State::Failed, None, Some("late".into()));
        assert_eq!(r.state, State::Done);
        let (page, _, _) = r.read(0, 10);
        assert_eq!(page.len(), 1);
    }
}
