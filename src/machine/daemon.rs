//! `anyr machine start`: dial out to AnyRouter and answer its calls.
//!
//! Wire format (see the anyrouter repo, `packages/contracts/src/machine`):
//! the cloud sends `{"type":"call","id","method","params"}`; this side answers
//! each with `{"type":"reply","id","ok":true,"result"}` or
//! `{"type":"reply","id","ok":false,"error":{"code","message"}}`, and sends a
//! `hello` after every connect. Every call returns at once; a session's work
//! is read later with `session.get` and a cursor.

use std::collections::BTreeMap;
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::Message;

use super::adapter;
use super::session::{self, Launch, Limits, Record, Shared, State};
use super::share;
use super::Policy;

type Ws = tungstenite::WebSocket<MaybeTlsStream<TcpStream>>;

const READ_POLL: Duration = Duration::from_millis(250);
const PING_EVERY: Duration = Duration::from_secs(25);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BACKOFF: Duration = Duration::from_secs(30);
const MAX_PROMPT: usize = 32 * 1024;
const MAX_ID: usize = 100;
const MAX_PAGE: usize = 200;
const KEEP_SESSIONS: usize = 20;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

struct Daemon<'a> {
    policy_path: PathBuf,
    log_dir: PathBuf,
    parsed: &'a crate::parse::ParsedArgs,
    env: &'a BTreeMap<String, String>,
    sessions: Vec<Shared>,
    /// Shares a caller stopped, by id and expiry. The daemon never writes
    /// `machine.json`, so a stop cannot race a command typed here; sharing
    /// the session again makes a new expiry and a new share.
    ended: Vec<(String, u64)>,
    limits: Limits,
    ctrl_rx: std::sync::mpsc::Receiver<CtrlReq>,
}

struct CtrlReq {
    raw: String,
    reply: std::sync::mpsc::Sender<String>,
}

pub(super) fn run(
    policy_path: &Path,
    parsed: &crate::parse::ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let bin = crate::help::invoked_bin();
    let policy = Policy::load(policy_path)?;
    if policy.folders.is_empty() {
        return Err(format!(
            "nothing is shared, so there is nothing to run. Share a folder first:\n  {bin} machine allow <name> <path> fx"
        ));
    }
    let token = super::token_from(&policy, env)
        .ok_or_else(|| format!("this computer is not paired. Run `{bin} machine pair` first"))?;
    let url = super::dial_url(&policy, parsed, env, &token)?;
    // Fail closed: without the sandbox no session may start, so none is offered.
    super::confine::check()?;
    let log_dir = policy_path
        .parent()
        .map(|d| d.join("machine"))
        .unwrap_or_else(|| PathBuf::from("machine"));
    create_private_dir(&log_dir)?;
    let limits = limits(env);
    unsafe {
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
    }
    let (ctrl_tx, ctrl_rx) = std::sync::mpsc::channel();
    listen_local(&log_dir, ctrl_tx)?;
    let mut d = Daemon {
        policy_path: policy_path.to_path_buf(),
        log_dir,
        parsed,
        env,
        sessions: Vec::new(),
        ended: Vec::new(),
        limits,
        ctrl_rx,
    };
    println!(
        "Machine {} sharing {} folder(s); edits and commands are refused. Ctrl-C stops it and every session.",
        super::mask_token(&token),
        policy.folders.len()
    );
    let code = d.connect_loop(&url, &token);
    d.stop_all();
    code
}

/// The design's limits. A local test may lower each one, never raise it.
fn limits(env: &BTreeMap<String, String>) -> Limits {
    let lower = |name: &str, max: Duration| {
        env.get(name)
            .and_then(|s| s.parse::<u64>().ok())
            .map(Duration::from_secs)
            .filter(|d| *d < max)
            .unwrap_or(max)
    };
    let max = Limits::default();
    Limits {
        turn: lower("ANYR_MACHINE_TURN_SECS", max.turn),
        idle: lower("ANYR_MACHINE_IDLE_SECS", max.idle),
        session: lower("ANYR_MACHINE_SESSION_SECS", max.session),
    }
}

fn create_private_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(())
}

enum End {
    Stop,
    Refused(String),
    Dropped(String),
}

impl Daemon<'_> {
    fn connect_loop(&mut self, url: &str, token: &str) -> Result<i32, String> {
        let mut backoff = Duration::from_secs(1);
        while !STOP.load(Ordering::SeqCst) {
            match connect(url, token) {
                Ok(mut ws) => {
                    println!("Connected to {}.", host_of(url));
                    backoff = Duration::from_secs(1);
                    match self.serve(&mut ws) {
                        End::Stop => {
                            let _ = ws.close(None);
                            let _ = ws.flush();
                            break;
                        }
                        End::Refused(m) => return Err(m),
                        End::Dropped(m) => println!("Disconnected: {m}. Sessions keep running."),
                    }
                }
                Err(End::Refused(m)) => return Err(m),
                Err(End::Dropped(m)) => println!("Could not connect: {m}"),
                Err(End::Stop) => break,
            }
            let until = Instant::now() + backoff;
            while Instant::now() < until && !STOP.load(Ordering::SeqCst) {
                self.drain_control();
                std::thread::sleep(Duration::from_millis(100));
            }
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
        println!("Stopping.");
        Ok(0)
    }

    fn serve(&mut self, ws: &mut Ws) -> End {
        if let Err(e) = ws.send(Message::text(self.hello().to_string())) {
            return End::Dropped(e.to_string());
        }
        let mut last_ping = Instant::now();
        loop {
            self.drain_control();
            if STOP.load(Ordering::SeqCst) {
                return End::Stop;
            }
            if last_ping.elapsed() >= PING_EVERY {
                if let Err(e) = ws.send(Message::Ping(Vec::new())) {
                    return End::Dropped(e.to_string());
                }
                last_ping = Instant::now();
            }
            match ws.read() {
                Ok(Message::Text(t)) => {
                    let Some(reply) = self.on_frame(t.as_str()) else {
                        continue;
                    };
                    if let Err(e) = ws.send(Message::text(reply.to_string())) {
                        return End::Dropped(e.to_string());
                    }
                }
                Ok(Message::Close(frame)) => {
                    let reason = frame.map(|f| f.reason.to_string()).unwrap_or_default();
                    // 4401: the token was revoked while connected.
                    if reason.contains("revoked") {
                        return End::Refused(format!("AnyRouter closed the connection: {reason}"));
                    }
                    return End::Dropped(
                        format!("closed by AnyRouter {reason}").trim().to_string(),
                    );
                }
                Ok(_) => {}
                Err(tungstenite::Error::Io(e))
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock
                            | std::io::ErrorKind::TimedOut
                            | std::io::ErrorKind::Interrupted
                    ) => {}
                Err(e) => return End::Dropped(e.to_string()),
            }
        }
    }

    fn hello(&self) -> Value {
        let policy = Policy::load(&self.policy_path).unwrap_or_default();
        let folders: Vec<Value> = policy
            .folders
            .iter()
            .map(|f| json!({ "name": f.name, "agents": f.agents }))
            .collect();
        let mut sessions: Vec<Value> = self
            .sessions
            .iter()
            .map(|s| s.lock().unwrap().summary())
            .collect();
        sessions.extend(share::listed(&policy, &self.ended));
        json!({
            "type": "hello",
            "version": env!("CARGO_PKG_VERSION"),
            "agents": adapter::names(),
            "folders": folders,
            "sessions": sessions,
        })
    }

    /// One frame from the cloud. Only `call` frames get a reply.
    fn on_frame(&mut self, raw: &str) -> Option<Value> {
        let v: Value = serde_json::from_str(raw).ok()?;
        if v["type"] != "call" {
            return None;
        }
        let id = v["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= MAX_ID)?
            .to_string();
        let method = v["method"].as_str().unwrap_or("");
        let out = match method {
            "session.start" => self.start(&v["params"]),
            "session.list" => self.list(),
            "session.get" => self.get(&v["params"]),
            "session.prompt" => self.prompt(&v["params"]),
            "session.stop" => self.stop(&v["params"]),
            "machine.info" => Ok(self.hello()),
            _ => Err(("unknown_method", format!("unknown method {method}"))),
        };
        Some(match out {
            Ok(result) => json!({ "type": "reply", "id": id, "ok": true, "result": result }),
            Err((code, message)) => json!({
                "type": "reply", "id": id, "ok": false, "error": { "code": code, "message": message },
            }),
        })
    }

    fn find(&self, id: &str) -> Option<Shared> {
        self.sessions
            .iter()
            .find(|s| s.lock().unwrap().id == id)
            .cloned()
    }

    fn start(&mut self, p: &Value) -> Result<Value, (&'static str, String)> {
        let field = |k: &str, max: usize| -> Result<String, (&'static str, String)> {
            p[k].as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= max)
                .map(String::from)
                .ok_or(("bad_request", format!("{k} is missing or too long")))
        };
        let request_id = field("requestId", MAX_ID)?;
        let agent = field("agent", MAX_ID)?;
        let folder = field("folder", MAX_ID)?;
        let prompt = field("prompt", MAX_PROMPT)?;
        if let Some(s) = self
            .sessions
            .iter()
            .find(|s| s.lock().unwrap().request_id == request_id)
        {
            return Ok(s.lock().unwrap().summary());
        }
        let outcome = self.try_start(&request_id, &agent, &folder, &prompt);
        self.log(json!({
            "method": "session.start", "requestId": request_id, "agent": agent, "folder": folder,
            "prompt": prompt,
            "outcome": match &outcome { Ok(v) => v["sessionId"].clone(), Err((c, _)) => json!(c) },
        }));
        outcome
    }

    fn try_start(
        &mut self,
        request_id: &str,
        agent: &str,
        folder: &str,
        prompt: &str,
    ) -> Result<Value, (&'static str, String)> {
        // Read the file again: `anyr machine deny` takes effect at once.
        let policy = Policy::load(&self.policy_path).map_err(|e| ("policy", e))?;
        let f = policy.folder(folder).ok_or((
            "not_allowed",
            format!("folder \"{folder}\" is not shared on this machine"),
        ))?;
        if !f.agents.iter().any(|a| a == agent) {
            return Err((
                "not_allowed",
                format!("agent \"{agent}\" is not allowed in \"{folder}\""),
            ));
        }
        let spec = adapter::get(agent)
            .ok_or(("not_allowed", format!("agent \"{agent}\" is not supported")))?;
        // A folder swapped for a symlink since `allow` is refused.
        let real = std::fs::canonicalize(&f.path).map_err(|_| {
            (
                "not_allowed",
                format!("folder \"{folder}\" no longer exists"),
            )
        })?;
        if real != f.path || !real.is_dir() {
            return Err((
                "not_allowed",
                format!("folder \"{folder}\" moved; share it again"),
            ));
        }
        // Checked again here: a policy written by hand, or by an older anyr.
        let config_dir = self.policy_path.parent().unwrap_or(Path::new("."));
        super::shareable(&real, config_dir).map_err(|e| ("not_allowed", e))?;
        if let Some(s) = self
            .sessions
            .iter()
            .find(|s| s.lock().unwrap().state.active())
        {
            let r = s.lock().unwrap();
            let message = if r.state == State::Idle {
                format!(
                    "session {} is waiting for input: send it a prompt or stop it",
                    r.id
                )
            } else {
                "a session is already running on this machine".into()
            };
            return Err(("busy", message));
        }
        let hosted =
            crate::hosted::session(agent, self.parsed, self.env).map_err(|e| ("agent", e))?;
        let real_bin = crate::hosted::agent_path(agent, &hosted.command, self.env)
            .map_err(|e| ("agent", e))?;
        let command = match spec.acp_bin {
            Some(bin) => crate::install::find_on_path(bin).ok_or((
                "agent",
                format!("\"{bin}\" is not on PATH, so {agent} cannot be driven"),
            ))?,
            None => real_bin.clone(),
        };
        let mut args = Vec::new();
        if spec.name == "fx" {
            args.extend(hosted.args);
        }
        args.extend(spec.args.iter().map(|s| (*s).to_string()));
        let id = new_id();
        // The allowlist is the gateway anyr resolved, not a base URL that ends
        // up in the agent's environment (Claude, Codex and opencode never set
        // ANYROUTER_BASE_URL, and a folder can point their variables elsewhere).
        let gateway = hosted.base_url;
        let mut agent_env = hosted.env;
        if let Some(var) = spec.agent_env {
            agent_env.insert(var.to_string(), real_bin);
        }
        adapter::lock(agent, &mut agent_env);
        let home = if agent == "fx" {
            self.log_dir.join("fx-home")
        } else {
            self.log_dir.join(format!("{agent}-home"))
        };
        session::fresh_home(&home).map_err(|e| ("agent", e))?;
        if agent == "fx" {
            let base_url = agent_env
                .get("ANYROUTER_BASE_URL")
                .ok_or(("agent", "no AnyRouter base URL for fx".to_string()))?;
            session::fx_home(&home, base_url, &hosted.model, hosted.context_window)
                .map_err(|e| ("agent", e))?;
        }
        let launch = Launch {
            command,
            args,
            env: agent_env,
            cwd: real,
            home,
            log: self.log_dir.join(format!("{id}.log")),
            limits: self.limits,
            agent: agent.to_string(),
            mode: spec.mode.map(str::to_string),
            gateway: Some(gateway),
        };
        let rec: Shared = Arc::new(Mutex::new(Record::new(
            id.clone(),
            request_id.into(),
            agent.into(),
            folder.into(),
        )));
        if agent == "fx" {
            session::fx_rules(&launch).map_err(|e| ("not_allowed", e))?;
        }
        session::spawn(launch, prompt.to_string(), rec.clone()).map_err(|e| ("agent", e))?;
        println!("Session {id} started: {agent} in \"{folder}\".");
        self.sessions.push(rec.clone());
        if self.sessions.len() > KEEP_SESSIONS {
            if let Some(i) = self
                .sessions
                .iter()
                .position(|s| !s.lock().unwrap().state.active())
            {
                self.sessions.remove(i);
            }
        }
        let summary = rec.lock().unwrap().summary();
        Ok(summary)
    }

    fn get(&mut self, p: &Value) -> Result<Value, (&'static str, String)> {
        let id = p["sessionId"].as_str().unwrap_or("");
        let after = p["after"].as_u64().unwrap_or(0);
        let limit = p["limit"]
            .as_u64()
            .map(|n| n as usize)
            .unwrap_or(MAX_PAGE)
            .clamp(1, MAX_PAGE);
        if id.starts_with(share::PREFIX) {
            let policy = Policy::load(&self.policy_path).map_err(|e| ("policy", e))?;
            let found = share::find(&policy, id, &self.ended)
                .ok_or(("not_found", format!("no session {id}")))?;
            let out = share::read(&policy, found, after, limit);
            self.log(json!({ "method": "session.get", "sessionId": id, "ok": out.is_ok() }));
            return out;
        }
        let s = self
            .find(id)
            .ok_or(("not_found", format!("no session {id}")))?;
        let mut r = s.lock().unwrap();
        let (events, next, more) = r.read(after, limit);
        let mut out = r.summary();
        out["events"] = json!(events);
        out["next"] = json!(next);
        out["more"] = json!(more);
        Ok(out)
    }

    fn list(&self) -> Result<Value, (&'static str, String)> {
        let policy = Policy::load(&self.policy_path).unwrap_or_default();
        let mut sessions: Vec<Value> = self
            .sessions
            .iter()
            .map(|s| s.lock().unwrap().summary())
            .collect();
        sessions.extend(share::listed(&policy, &self.ended));
        Ok(json!({ "sessions": sessions }))
    }

    fn prompt(&mut self, p: &Value) -> Result<Value, (&'static str, String)> {
        let id = p["sessionId"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= MAX_ID)
            .ok_or((
                "bad_request",
                "sessionId is missing or too long".to_string(),
            ))?;
        let text = p["prompt"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty() && s.len() <= MAX_PROMPT)
            .ok_or(("bad_request", "prompt is missing or too long".to_string()))?;
        if id.starts_with(share::PREFIX) {
            self.log(
                json!({ "method": "session.prompt", "sessionId": id, "refused": "not_allowed" }),
            );
            return Err((
                "not_allowed",
                "a shared session is read-only: it was not started by anyr machine and may approve actions on its own".to_string(),
            ));
        }
        let s = self
            .find(id)
            .ok_or(("not_found", format!("no session {id}")))?;
        if let Err(e) = session::enqueue(&s, text) {
            self.log(json!({ "method": "session.prompt", "sessionId": id, "refused": e.0 }));
            return Err(e);
        }
        println!("Session {id}: input queued.");
        self.log(json!({ "method": "session.prompt", "sessionId": id, "prompt": text }));
        let summary = s.lock().unwrap().summary();
        Ok(summary)
    }

    fn stop(&mut self, p: &Value) -> Result<Value, (&'static str, String)> {
        let id = p["sessionId"].as_str().unwrap_or("");
        if id.starts_with(share::PREFIX) {
            let policy = Policy::load(&self.policy_path).map_err(|e| ("policy", e))?;
            let found = share::find(&policy, id, &self.ended)
                .cloned()
                .ok_or(("not_found", format!("no session {id}")))?;
            self.ended.push((found.id.clone(), found.expires_ms));
            println!("Share {id}: ended. The fx session keeps running.");
            self.log(json!({ "method": "session.stop", "sessionId": id }));
            let mut out = found.summary();
            out["state"] = json!("stopped");
            return Ok(out);
        }
        let s = self
            .find(id)
            .ok_or(("not_found", format!("no session {id}")))?;
        let mut r = s.lock().unwrap();
        if r.state.active() {
            r.stop_requested = true;
            println!("Session {id}: stop requested.");
        }
        let out = r.summary();
        drop(r);
        self.log(json!({ "method": "session.stop", "sessionId": id }));
        Ok(out)
    }

    /// Daemon exit: stop every running session and wait for its group to go.
    fn stop_all(&mut self) {
        for s in &self.sessions {
            s.lock().unwrap().stop_requested = true;
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline
            && self
                .sessions
                .iter()
                .any(|s| s.lock().unwrap().pgid.is_some())
        {
            std::thread::sleep(Duration::from_millis(100));
        }
        for s in &self.sessions {
            let mut r = s.lock().unwrap();
            if let Some(pgid) = r.pgid.take() {
                session::kill_group(pgid);
            }
            if r.state.active() {
                r.finish(State::Stopped, None, Some("daemon stopped".into()));
            }
        }
    }

    fn drain_control(&mut self) {
        while let Ok(req) = self.ctrl_rx.try_recv() {
            let reply = self.on_frame(&req.raw).unwrap_or_else(|| {
                json!({
                    "type": "reply", "id": "", "ok": false,
                    "error": { "code": "bad_request", "message": "not a call" },
                })
            });
            let _ = req.reply.send(reply.to_string());
        }
    }

    /// Full local record of what was asked, including the prompt.
    fn log(&self, mut line: Value) {
        use std::io::Write as _;
        #[cfg(unix)]
        use std::os::unix::fs::OpenOptionsExt as _;
        line["ts"] = json!(crate::autoupdate::now_secs());
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        opts.mode(0o600);
        if let Ok(mut f) = opts.open(self.log_dir.join("log.jsonl")) {
            let _ = writeln!(f, "{line}");
        }
    }
}

fn control_socket(log_dir: &Path) -> PathBuf {
    log_dir.join("control.sock")
}

/// Local control for `anyr machine sessions|output|send|stop`. One JSON line in,
/// one reply line out, the same call frames the cloud sends.
fn listen_local(log_dir: &Path, tx: std::sync::mpsc::Sender<CtrlReq>) -> Result<(), String> {
    use std::io::{BufRead as _, Write as _};
    use std::os::unix::net::UnixListener;
    let path = control_socket(log_dir);
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)
        .map_err(|e| format!("could not listen on {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("could not listen on {}: {e}", path.display()))?;
    std::thread::spawn(move || {
        while !STOP.load(Ordering::SeqCst) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                        let mut line = String::new();
                        let Ok(dup) = stream.try_clone() else {
                            return;
                        };
                        if std::io::BufReader::new(dup).read_line(&mut line).is_err() {
                            return;
                        }
                        let (reply_tx, reply_rx) = std::sync::mpsc::channel();
                        if tx
                            .send(CtrlReq {
                                raw: line,
                                reply: reply_tx,
                            })
                            .is_err()
                        {
                            return;
                        }
                        let Ok(reply) = reply_rx.recv_timeout(Duration::from_secs(10)) else {
                            return;
                        };
                        let _ = writeln!(stream, "{reply}");
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(_) => break,
            }
        }
    });
    Ok(())
}

fn new_id() -> String {
    use std::io::Read as _;
    let mut b = [0u8; 12];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(&mut b);
    }
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("ms_{hex}")
}

fn host_of(url: &str) -> &str {
    url.split("://")
        .nth(1)
        .and_then(|r| r.split('/').next())
        .unwrap_or(url)
}

fn connect(url: &str, token: &str) -> Result<Ws, End> {
    use tungstenite::client::IntoClientRequest as _;
    use tungstenite::http::header::AUTHORIZATION;
    use tungstenite::http::HeaderValue;
    let mut req = url
        .into_client_request()
        .map_err(|e| End::Refused(format!("invalid machine URL: {e}")))?;
    let auth = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| End::Refused("the machine token has invalid characters".into()))?;
    req.headers_mut().insert(AUTHORIZATION, auth);
    let uri = req.uri();
    let tls = uri.scheme_str() == Some("wss");
    let host = uri
        .host()
        .unwrap_or_default()
        .trim_matches(['[', ']'])
        .to_string();
    let port = uri.port_u16().unwrap_or(if tls { 443 } else { 80 });
    let tcp = dial(&host, port).map_err(End::Dropped)?;
    let _ = tcp.set_read_timeout(Some(CONNECT_TIMEOUT));
    let _ = tcp.set_write_timeout(Some(CONNECT_TIMEOUT));
    let connector = tungstenite::Connector::Rustls(crate::tls::client_config());
    let ws = match tungstenite::client_tls_with_config(req, tcp, None, Some(connector)) {
        Ok((ws, _)) => ws,
        Err(tungstenite::HandshakeError::Failure(tungstenite::Error::Http(resp)))
            if matches!(resp.status().as_u16(), 401 | 403) =>
        {
            return Err(End::Refused(format!(
                "AnyRouter refused this machine token ({}). It may be revoked: run `anyr machine unpair`, then `anyr machine pair`.",
                resp.status().as_u16()
            )));
        }
        Err(e) => return Err(End::Dropped(e.to_string())),
    };
    let sock = match ws.get_ref() {
        MaybeTlsStream::Plain(s) => s,
        MaybeTlsStream::Rustls(s) => s.get_ref(),
        _ => return Err(End::Dropped("unsupported stream".into())),
    };
    let _ = sock.set_read_timeout(Some(READ_POLL));
    Ok(ws)
}

fn dial(host: &str, port: u16) -> Result<TcpStream, String> {
    use std::net::ToSocketAddrs as _;
    let addrs = (host, port)
        .to_socket_addrs()
        .map_err(|e| format!("could not resolve {host}: {e}"))?;
    let mut last = format!("{host} resolved to no address");
    for a in addrs {
        match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
            Ok(s) => return Ok(s),
            Err(e) => last = format!("could not connect to {a}: {e}"),
        }
    }
    Err(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_random_and_prefixed() {
        let a = new_id();
        assert!(a.starts_with("ms_") && a.len() == 27);
        assert_ne!(a, new_id());
    }

    #[test]
    fn list_get_prompt_and_unknown_methods_answer() {
        let env = BTreeMap::new();
        let parsed = crate::parse::parse_cli_args(["anyr", "machine", "start"]).unwrap();
        let dir = crate::test_dir::TestDir::new("machine-frames");
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut d = Daemon {
            policy_path: dir.join("machine.json"),
            log_dir: dir.join("machine"),
            parsed: &parsed,
            env: &env,
            sessions: Vec::new(),
            ended: Vec::new(),
            limits: Limits::default(),
            ctrl_rx: rx,
        };
        let mut frame = |method: &str, params: &str| {
            d.on_frame(&format!(
                r#"{{"type":"call","id":"1","method":"{method}","params":{params}}}"#
            ))
            .unwrap()
        };
        assert_eq!(frame("nope", "{}")["error"]["code"], "unknown_method");
        let list = frame("session.list", "{}");
        assert_eq!(list["ok"], true);
        assert!(list["result"]["sessions"].as_array().unwrap().is_empty());
        assert_eq!(
            frame("session.get", r#"{"sessionId":"ms_x"}"#)["error"]["code"],
            "not_found"
        );
        assert_eq!(
            frame("session.stop", r#"{"sessionId":"ms_x"}"#)["error"]["code"],
            "not_found"
        );
        assert_eq!(
            frame("session.prompt", "{}")["error"]["code"],
            "bad_request"
        );
        assert_eq!(
            frame("session.prompt", r#"{"sessionId":"ms_x","prompt":"hi"}"#)["error"]["code"],
            "not_found"
        );
    }

    #[test]
    fn host_of_drops_scheme_and_path() {
        assert_eq!(
            host_of("wss://anyrouter.dev/api/v1/machines/connect"),
            "anyrouter.dev"
        );
    }
}
