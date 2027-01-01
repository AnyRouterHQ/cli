//! `anyr machine`: let your own AnyRouter account start a coding agent on this
//! computer, step 1 of the remote coding agents design.
//!
//! Security model, in the order a request meets it:
//! - Off by default. Nothing runs until a folder is shared here with
//!   `anyr machine allow`. The cloud cannot add folders or agents.
//! - Outbound only. `anyr machine start` dials a WebSocket to AnyRouter with
//!   a machine token (`mt_…`), never an inference key. It opens no port.
//! - The cloud sends an agent name, a folder name and a prompt. It never sends
//!   a path, a command line, flags or environment. This file maps both names
//!   to a fixed argv and a folder that is resolved again before each start.
//! - No edits or commands granted. Agents start in their ask mode, the
//!   client offers no file or terminal access, and every permission request
//!   is rejected.
//! - Reads stay in the folder. The agent reads without asking, so it runs in
//!   an OS sandbox (`confine`: Landlock on Linux, `sandbox-exec` on macOS)
//!   that lets it read the shared folder, a fresh home of its own and the
//!   system files a program needs to start, and write only that home. Your
//!   home folder, ~/.anyrouter, ~/.ssh, other folders, temp dirs, the etc
//!   and var of /usr/local and Homebrew, and other processes' /proc stay
//!   closed; it can still learn that a path exists. No descriptor the daemon
//!   holds passes to it. Where the sandbox cannot be applied, no session
//!   starts. The sandbox confines files, not what runs, and ask mode is what
//!   refuses commands. It also keeps the agent off this machine. Unix
//!   sockets are refused (session bus, systemd --user, gpg-agent, rootless
//!   Docker could start a program outside the sandbox). On Linux the parent
//!   allows a TCP socket only to the gateway anyr resolved for the account
//!   (not a base URL the agent or the shared folder names) and its port, and
//!   TCP or UDP port 53 to the system resolvers. Other protocols,
//!   including SCTP, cannot be opened. There, a gateway the user set to a
//!   loopback or LAN address is allowed only at that exact socket. On macOS
//!   the Seatbelt profile can only limit by port (`localhost` or `*`), so
//!   the agent can reach other hosts, this machine and the LAN included, on
//!   the gateway's port and port 53. Where the sandbox cannot be applied, no
//!   session starts. Windows has no `anyr machine`.
//!   A folder that is or holds your home or the config folder,
//!   or is, holds or sits in a dot entry or Library in your home (or where
//!   one links to) is refused.
//! - A short, fixed environment: the launch settings, HOME, TMPDIR, PATH and
//!   the locale. The daemon's own variables (tokens included) stay out.
//! - No web tools. fx runs them without asking, so its home's settings deny
//!   them (`session::fx_home`).
//! - One session at a time, and it holds the machine while it waits for
//!   input. Limits: 30 minutes a turn, 30 minutes idle, 2 hours a session,
//!   two queued prompts. The whole process group is killed on stop, on
//!   timeout and when the daemon exits.
//!
//! Unix only: stopping an agent means signalling its process group.

#![cfg(all(feature = "native", unix))]

mod adapter;
mod confine;
mod daemon;
mod net;
mod session;
mod share;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

pub(crate) const TOKEN_PREFIX: &str = "mt_";
const TOKEN_ENV: &str = "ANYR_MACHINE_TOKEN";
const URL_ENV: &str = "ANYR_MACHINE_URL";
const API_ENV: &str = "ANYR_MACHINE_API";
const DEFAULT_API_BASE: &str = "https://anyrouter.dev/api/v1";
const POLICY_FILE: &str = "machine.json";
const FOLDER_NAME_MAX: usize = 40;

const USAGE: &str = "Usage:
  anyr machine                         Show what is shared and whether it is paired
  anyr machine allow <name> <path> <agent>…  Share a folder with these agents (fx, claude, codex, opencode)
  anyr machine deny <name>             Stop sharing a folder
  anyr machine pair [machine name]     Pair this computer with your account
  anyr machine unpair                  Revoke this computer's machine token
  anyr machine start [--model <id>]    Connect and run sessions (foreground)
  anyr machine sessions                List sessions of the running daemon
  anyr machine output <session> [after]  Read a session's output
  anyr machine send <session> <text>   Send input to a running session
  anyr machine stop <session>          Stop a running session
  anyr machine share <fx session> --expires <30m|2h|1d> [--history]
                                       Let your machines tools read an fx session started here
  anyr machine unshare <fx session>    Stop sharing it";

pub fn run(
    parsed: &crate::parse::ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let words: Vec<&str> = parsed.passthrough.iter().map(String::as_str).collect();
    let path = policy_path(env);
    crate::cmd::dispatch::usage_exit(match words.as_slice() {
        [] | ["status"] => status(&path, env),
        ["allow", name, folder, agents @ ..] if !agents.is_empty() => {
            allow(&path, name, folder, agents)
        }
        ["deny", name] => deny(&path, name),
        ["pair"] => pair(&path, parsed, env, None),
        ["pair", name] => pair(&path, parsed, env, Some(name)),
        ["unpair"] => unpair(&path, parsed, env),
        ["start"] => daemon::run(&path, parsed, env),
        ["sessions"] => list_sessions(&path),
        ["output", id] => read_output(&path, id, None),
        ["output", id, after] => read_output(&path, id, Some(after)),
        ["send", id, text @ ..] if !text.is_empty() => send_input(&path, id, &text.join(" ")),
        ["stop", id] => stop_session(&path, id),
        ["share", id] => share_session(&path, id, parsed),
        ["unshare", id] => unshare_session(&path, id),
        _ => Err(crate::exit::tag(crate::exit::USAGE, USAGE)),
    })
}

pub(crate) fn policy_path(env: &BTreeMap<String, String>) -> PathBuf {
    let config = crate::config::resolve_config_path(None, env);
    config
        .parent()
        .map(|d| d.join(POLICY_FILE))
        .unwrap_or_else(|| PathBuf::from(POLICY_FILE))
}

/// One shared folder: where it is and which agents may start there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Folder {
    pub name: String,
    pub path: PathBuf,
    pub agents: Vec<String>,
}

/// Everything in `machine.json`. Written only by commands typed on this
/// computer; the daemon only reads it.
#[derive(Debug, Default, Clone)]
pub(crate) struct Policy {
    pub folders: Vec<Folder>,
    pub machine_id: Option<String>,
    /// The machine API the pairing was made with. The id and the token are
    /// only good there, and the token is never sent anywhere else.
    pub server: Option<String>,
    pub token: Option<String>,
    /// fx sessions started outside `anyr machine` that may be read.
    pub shares: Vec<share::Share>,
}

impl Policy {
    pub(crate) fn load(path: &Path) -> Result<Self, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("could not read {}: {e}", path.display())),
        };
        let v: Value = serde_json::from_str(&text)
            .map_err(|e| format!("{} is not valid JSON: {e}", path.display()))?;
        let mut folders = Vec::new();
        if let Some(map) = v.get("folders").and_then(Value::as_object) {
            for (name, f) in map {
                let path = f.get("path").and_then(Value::as_str).unwrap_or_default();
                let agents = f
                    .get("agents")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(Value::as_str)
                            .map(String::from)
                            .collect()
                    })
                    .unwrap_or_default();
                folders.push(Folder {
                    name: name.clone(),
                    path: PathBuf::from(path),
                    agents,
                });
            }
        }
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(String::from);
        Ok(Self {
            folders,
            machine_id: s("machine_id"),
            server: s("server"),
            token: s("token"),
            shares: v
                .get("shares")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(share::Share::from_json).collect())
                .unwrap_or_default(),
        })
    }

    fn save(&self, path: &Path) -> Result<(), String> {
        let mut folders = serde_json::Map::new();
        for f in &self.folders {
            folders.insert(
                f.name.clone(),
                json!({ "path": f.path.display().to_string(), "agents": f.agents }),
            );
        }
        let mut v = json!({ "folders": folders });
        if let Some(id) = &self.machine_id {
            v["machine_id"] = json!(id);
        }
        if let Some(server) = &self.server {
            v["server"] = json!(server);
        }
        if let Some(t) = &self.token {
            v["token"] = json!(t);
        }
        if !self.shares.is_empty() {
            let shares: Vec<Value> = self.shares.iter().map(share::Share::to_json).collect();
            v["shares"] = json!(shares);
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
        }
        write_private(
            path,
            &format!("{}\n", serde_json::to_string_pretty(&v).unwrap()),
        )
    }

    pub(crate) fn folder(&self, name: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.name == name)
    }
}

/// Write a file only its owner can read: it holds the machine token.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    crate::config::write_private(&tmp, text.as_bytes())
        .map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("could not write {}: {e}", path.display()))
}

fn valid_folder_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= FOLDER_NAME_MAX
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
}

fn known_agent(name: &str) -> bool {
    adapter::get(name).is_some()
}

fn allow(path: &Path, name: &str, folder: &str, agents: &[&str]) -> Result<i32, String> {
    if !valid_folder_name(name) {
        return Err(crate::exit::tag(
            crate::exit::USAGE,
            format!("folder name \"{name}\" must be 1 to {FOLDER_NAME_MAX} letters, digits, '-', '_' or '.'"),
        ));
    }
    for a in agents {
        if !known_agent(a) {
            let names = adapter::names();
            return Err(crate::exit::tag(
                crate::exit::USAGE,
                format!(
                    "agent \"{a}\" is not supported yet; supported: {}",
                    names.join(", ")
                ),
            ));
        }
    }
    let real = std::fs::canonicalize(folder)
        .map_err(|e| format!("could not resolve folder {folder}: {e}"))?;
    if !real.is_dir() {
        return Err(format!("{} is not a folder", real.display()));
    }
    shareable(&real, path.parent().unwrap_or(Path::new(".")))?;
    let mut policy = Policy::load(path)?;
    policy.folders.retain(|f| f.name != name);
    // A share was checked against the folder as it was.
    policy.shares.retain(|s| s.folder != name);
    let mut list: Vec<String> = agents.iter().map(|s| s.to_string()).collect();
    list.dedup();
    policy.folders.push(Folder {
        name: name.to_string(),
        path: real.clone(),
        agents: list.clone(),
    });
    policy.save(path)?;
    println!(
        "Shared {} as \"{name}\" with {}.",
        real.display(),
        list.join(", ")
    );
    println!("Agents there start in ask mode, and every edit or command they ask for is refused.");
    println!("They read without asking, but a sandbox keeps them to this folder, a home of their");
    println!("own and system files: your home folder, saved keys and other folders stay closed.");
    println!("What they read goes to the model and to your account's machines tools.");
    println!("Their web tools are off.");
    Ok(0)
}

/// The sandbox can only open folders, never close one inside them, so a
/// shared folder must not be or hold your home or the config folder, and
/// must not be, hold or sit in the daemon's own files or any dot entry or
/// Library in your home (~/.ssh, ~/.aws, ~/.config, keychains), by its name
/// or by where it links to. A link to your home or above it is left out:
/// that place is refused already, and closing it would close every folder.
pub(crate) fn shareable(real: &Path, config_dir: &Path) -> Result<(), String> {
    let canonical = |p: PathBuf| std::fs::canonicalize(&p).unwrap_or(p);
    let config = canonical(config_dir.to_path_buf());
    let mut closed = vec![canonical(config.join("machine"))];
    let mut above = vec![config];
    if let Some(home) = dirs_home() {
        for entry in std::fs::read_dir(&home).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().starts_with('.') || name == "Library" {
                let target = canonical(entry.path());
                if !home.starts_with(&target) {
                    closed.push(target);
                }
                closed.push(entry.path());
            }
        }
        above.push(home);
    }
    let holds = |p: &PathBuf| p.starts_with(real);
    if real.parent().is_none()
        || above.iter().any(holds)
        || closed.iter().any(|p| holds(p) || real.starts_with(p))
    {
        return Err(format!(
            "refusing to share {}: pick a project folder, not / or your home folder (or a folder that holds it), a dot folder or Library in your home (or where one links to), or AnyRouter's config folder",
            real.display()
        ));
    }
    Ok(())
}

fn hostname() -> String {
    let mut buf = [0u8; 256];
    let ok = unsafe { libc::gethostname(buf.as_mut_ptr().cast(), buf.len()) } == 0;
    let end = buf.iter().position(|b| *b == 0).unwrap_or(0);
    let name = if ok {
        String::from_utf8_lossy(&buf[..end]).to_string()
    } else {
        String::new()
    };
    let name: String = name.chars().take(FOLDER_NAME_MAX).collect();
    if name.is_empty() {
        "machine".into()
    } else {
        name
    }
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .and_then(|h| std::fs::canonicalize(h).ok())
}

fn deny(path: &Path, name: &str) -> Result<i32, String> {
    let mut policy = Policy::load(path)?;
    let before = policy.folders.len();
    policy.folders.retain(|f| f.name != name);
    if policy.folders.len() == before {
        println!("\"{name}\" was not shared.");
        return Ok(0);
    }
    policy.shares.retain(|s| s.folder != name);
    policy.save(path)?;
    println!(
        "Stopped sharing \"{name}\". A running daemon picks this up at the next start request."
    );
    Ok(0)
}

fn status(path: &Path, env: &BTreeMap<String, String>) -> Result<i32, String> {
    let policy = Policy::load(path)?;
    let bin = crate::help::invoked_bin();
    println!("Policy  {}", path.display());
    match (&policy.machine_id, token_from(&policy, env)) {
        (_, Some(t)) => println!(
            "Paired  yes ({}{})",
            policy
                .machine_id
                .as_deref()
                .map(|i| format!("{i}, "))
                .unwrap_or_default(),
            mask_token(&t)
        ),
        _ => println!("Paired  no. Run `{bin} machine pair`."),
    }
    if policy.folders.is_empty() {
        println!("Shared  nothing. Run `{bin} machine allow <name> <path> fx`.");
    } else {
        println!("Shared folders:");
        for f in &policy.folders {
            println!(
                "  {:<16} {}  [{}]",
                f.name,
                f.path.display(),
                f.agents.join(", ")
            );
        }
    }
    Ok(0)
}

pub(crate) fn token_from(policy: &Policy, env: &BTreeMap<String, String>) -> Option<String> {
    env.get(TOKEN_ENV)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| policy.token.clone())
        .filter(|t| t.starts_with(TOKEN_PREFIX))
}

pub(crate) fn mask_token(t: &str) -> String {
    let tail: String = t
        .chars()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    format!("{TOKEN_PREFIX}…{tail}")
}

/// https, or cleartext only to this computer. A user name in the URL is
/// refused: it can make another host read like this one.
fn safe_url(url: &str, secure: &str, clear: &str) -> bool {
    fn authority(rest: &str) -> &str {
        &rest[..rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len())]
    }
    if let Some(rest) = url.strip_prefix(secure) {
        let host = authority(rest);
        return !host.is_empty() && !host.contains('@');
    }
    url.strip_prefix(clear).is_some_and(|rest| {
        let host = authority(rest);
        ["127.0.0.1:", "localhost:", "[::1]:"].iter().any(|name| {
            host.strip_prefix(name)
                .is_some_and(|port| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()))
        })
    })
}

/// The machine API: `ANYR_MACHINE_API`, else `/v1` on the gateway every other
/// command uses (`--base-url`, `ANYROUTER_BASE_URL`, the account's
/// `base_url`, production). Pairing sends the management key here.
fn api_base(
    parsed: &crate::parse::ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<String, String> {
    let (base, what) = match env.get(API_ENV) {
        Some(base) => (base.clone(), API_ENV),
        None => {
            // A config that cannot be read must not send a key to the default.
            let flag = crate::parse::get_string_flag(&parsed.flags, "config");
            let config = crate::config::resolve_config_path(flag.as_deref(), env);
            crate::config::load_config(&config)?;
            let gateway = crate::api::context(parsed, env)?.base;
            (crate::http::join_api(&gateway, "/v1"), "the base URL")
        }
    };
    if safe_url(&base, "https://", "http://") {
        Ok(base.trim_end_matches('/').to_string())
    } else {
        Err(format!(
            "{what} must be an https:// URL (http:// only to this computer)"
        ))
    }
}

/// A pairing belongs to the server that made it.
fn same_server(policy: &Policy, base: &str) -> Result<(), String> {
    let paired = policy.server.as_deref().unwrap_or(DEFAULT_API_BASE);
    if paired == base {
        return Ok(());
    }
    Err(format!(
        "this computer is paired with {paired}, not {base}. Point anyr at the paired server (--base-url or ANYROUTER_BASE_URL)"
    ))
}

/// The API base as a WebSocket URL.
fn socket_base(base: &str) -> String {
    base.replacen("http", "ws", 1)
}

/// Scheme and host of a URL.
fn origin(url: &str) -> &str {
    let start = url.find("://").map_or(0, |i| i + 3);
    let end = url[start..]
        .find(['/', '\\', '?', '#'])
        .map_or(url.len(), |i| start + i);
    &url[..end]
}

/// Where the socket goes: `ANYR_MACHINE_URL`, else the API's own host.
fn connect_url(env: &BTreeMap<String, String>, base: &str) -> Result<String, String> {
    let url = env
        .get(URL_ENV)
        .cloned()
        .unwrap_or_else(|| format!("{}/machines/connect", socket_base(base)));
    // The token rides this socket: cleartext only to this computer itself.
    if safe_url(&url, "wss://", "ws://") {
        Ok(url)
    } else {
        Err(format!(
            "{URL_ENV} must be a wss:// URL (ws:// only to this computer)"
        ))
    }
}

/// Where `start` dials with `token`. A saved token goes only to the server it
/// was paired with; one from the environment comes with its own choice.
pub(crate) fn dial_url(
    policy: &Policy,
    parsed: &crate::parse::ParsedArgs,
    env: &BTreeMap<String, String>,
    token: &str,
) -> Result<String, String> {
    let base = api_base(parsed, env)?;
    let saved = policy.token.as_deref() == Some(token);
    if saved {
        same_server(policy, &base)?;
    }
    let url = connect_url(env, &base)?;
    if saved && origin(&url) != origin(&socket_base(&base)) {
        return Err(format!(
            "{URL_ENV} is not on {base}, the server this computer is paired with"
        ));
    }
    Ok(url)
}

/// Pairing and unpairing take a management key (`ak_…`) with the `machines`
/// scope. The cloud refuses the inference key: a machine runs agents that
/// can read this computer's files, so a model key must not pair one.
fn management_key(
    parsed: &crate::parse::ParsedArgs,
    env: &BTreeMap<String, String>,
    what: &str,
) -> Result<String, String> {
    crate::api::context(parsed, env)?
        .management_key
        .ok_or_else(|| {
            crate::api::management_key_missing(&format!("{what} needs"), "the machines scope")
        })
}

/// `machine pair`: a management key with the `machines` scope mints a
/// machine token for this computer. The token can only hold the machine's
/// socket; it cannot call models or any API.
fn pair(
    path: &Path,
    parsed: &crate::parse::ParsedArgs,
    env: &BTreeMap<String, String>,
    name: Option<&str>,
) -> Result<i32, String> {
    let mut policy = Policy::load(path)?;
    if policy.token.is_some() {
        println!(
            "Already paired ({}). Run `anyr machine unpair` first to pair again.",
            policy.machine_id.as_deref().unwrap_or("unknown id")
        );
        return Ok(0);
    }
    let key = management_key(parsed, env, "machine pair")?;
    let name = name.map(str::to_string).unwrap_or_else(hostname);
    let server = api_base(parsed, env)?;
    let url = format!("{server}/machines");
    let body = json!({ "name": name }).to_string();
    let (status, resp) = crate::http::http_post(&url, Some(&key), Some(&body))?;
    let v: Value = serde_json::from_str(&resp).unwrap_or(Value::Null);
    let token = v.get("token").and_then(Value::as_str).unwrap_or_default();
    let id = v.get("id").and_then(Value::as_str).unwrap_or_default();
    if !(200..300).contains(&status) || !token.starts_with(TOKEN_PREFIX) || id.is_empty() {
        return Err(format!(
            "pairing failed ({status}): {}",
            crate::http::error_message(status, &resp)
        ));
    }
    policy.token = Some(token.to_string());
    policy.machine_id = Some(id.to_string());
    policy.server = Some(server);
    policy.save(path)?;
    println!("Paired \"{name}\" as {id} ({}).", mask_token(token));
    println!("The token is in {} (mode 600).", path.display());
    Ok(0)
}

/// `machine unpair`: revoke in the cloud (which also closes a live socket),
/// then forget the token here.
fn unpair(
    path: &Path,
    parsed: &crate::parse::ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let mut policy = Policy::load(path)?;
    let Some(id) = policy.machine_id.clone() else {
        println!("Not paired.");
        return Ok(0);
    };
    let key = management_key(parsed, env, "machine unpair")?;
    // Another server answers 404 for this id, which would forget a live token.
    let server = api_base(parsed, env)?;
    same_server(&policy, &server)?;
    let url = format!("{server}/machines/{id}");
    let (status, resp) = crate::http::http_delete(&url, Some(&key))?;
    if !(200..300).contains(&status) && status != 404 {
        return Err(format!(
            "could not revoke {id} ({status}): {}",
            crate::http::error_message(status, &resp)
        ));
    }
    policy.token = None;
    policy.machine_id = None;
    policy.server = None;
    policy.save(path)?;
    println!("Revoked {id}. Its token no longer connects.");
    Ok(0)
}

fn not_running() -> String {
    let bin = crate::help::invoked_bin();
    format!("anyr machine is not running. Start it with `{bin} machine start`.")
}

fn socket_path(policy: &Path) -> PathBuf {
    policy
        .parent()
        .unwrap_or(Path::new("."))
        .join("machine")
        .join("control.sock")
}

/// One call to the running daemon, over the local socket. The same methods the
/// cloud sends on the WebSocket.
fn call_daemon(policy: &Path, method: &str, params: Value) -> Result<Value, String> {
    use std::io::{BufRead as _, Write as _};
    let path = socket_path(policy);
    let mut stream = std::os::unix::net::UnixStream::connect(&path).map_err(|_| not_running())?;
    let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let frame = json!({ "type": "call", "id": "local", "method": method, "params": params });
    writeln!(stream, "{frame}")
        .map_err(|e| format!("could not talk to the running anyr machine: {e}"))?;
    let mut line = String::new();
    std::io::BufReader::new(&stream)
        .read_line(&mut line)
        .map_err(|e| format!("could not talk to the running anyr machine: {e}"))?;
    if line.is_empty() {
        return Err("the running anyr machine closed the connection".into());
    }
    let v: Value = serde_json::from_str(&line)
        .map_err(|_| "the running anyr machine sent a bad reply".to_string())?;
    if v["ok"] == true {
        Ok(v["result"].clone())
    } else {
        Err(v["error"]["message"]
            .as_str()
            .unwrap_or("the machine refused")
            .to_string())
    }
}

fn list_sessions(policy: &Path) -> Result<i32, String> {
    let result = call_daemon(policy, "session.list", json!({}))?;
    let sessions = result["sessions"].as_array().cloned().unwrap_or_default();
    if sessions.is_empty() {
        println!("No sessions.");
        return Ok(0);
    }
    for s in sessions {
        println!(
            "{}  {}  {}  {}",
            s["sessionId"].as_str().unwrap_or(""),
            s["agent"].as_str().unwrap_or(""),
            s["folder"].as_str().unwrap_or(""),
            s["state"].as_str().unwrap_or("")
        );
    }
    Ok(0)
}

fn read_output(policy: &Path, id: &str, after: Option<&str>) -> Result<i32, String> {
    let after = match after {
        None => 0,
        Some(s) => s.parse::<u64>().map_err(|_| {
            crate::exit::tag(crate::exit::USAGE, format!("after \"{s}\" is not a number"))
        })?,
    };
    let result = call_daemon(
        policy,
        "session.get",
        json!({ "sessionId": id, "after": after }),
    )?;
    let events = result["events"].as_array().cloned().unwrap_or_default();
    if events.is_empty() {
        println!("state {}", result["state"].as_str().unwrap_or("unknown"));
        return Ok(0);
    }
    for ev in events {
        match ev["kind"].as_str() {
            Some("message") => println!("{}", ev["text"].as_str().unwrap_or("")),
            Some("permission") => {
                println!("refused {}", ev["title"].as_str().unwrap_or("a tool"))
            }
            Some("state") => println!("state {}", ev["state"].as_str().unwrap_or("")),
            Some(kind) => println!("{kind}"),
            None => {}
        }
    }
    Ok(0)
}

fn send_input(policy: &Path, id: &str, text: &str) -> Result<i32, String> {
    call_daemon(
        policy,
        "session.prompt",
        json!({ "sessionId": id, "prompt": text }),
    )?;
    println!("Queued input for {id}.");
    Ok(0)
}

fn stop_session(policy: &Path, id: &str) -> Result<i32, String> {
    let result = call_daemon(policy, "session.stop", json!({ "sessionId": id }))?;
    println!(
        "Stop requested for {id} ({}).",
        result["state"].as_str().unwrap_or("unknown")
    );
    Ok(0)
}

fn share_session(path: &Path, id: &str, parsed: &crate::parse::ParsedArgs) -> Result<i32, String> {
    let expires = crate::parse::get_string_flag(&parsed.flags, "expires").ok_or_else(|| {
        crate::exit::tag(
            crate::exit::USAGE,
            "a share needs --expires, such as --expires 2h (at most 24h)",
        )
    })?;
    let expires = expires.as_str();
    let history = parsed.flag_true("history");
    let expiry =
        share::parse_expiry(expires).map_err(|e| crate::exit::tag(crate::exit::USAGE, e))?;
    let mut policy = Policy::load(path)?;
    let made = share::make(&policy, id, expiry, history)?;
    let now = share::now_ms();
    policy.shares.retain(|s| s.id != id && !s.expired(now));
    policy.shares.push(made.clone());
    policy.save(path)?;
    println!(
        "Shared fx session {id} in \"{}\" as {}{id} for {expires}.",
        made.folder,
        share::PREFIX
    );
    if history {
        println!("Your machines tools can read all of its saved turns, not send to it.");
    } else {
        println!("Your machines tools can read the turns it saves from now on, not send to it.");
    }
    println!("Stop with: anyr machine unshare {id}");
    Ok(0)
}

fn unshare_session(path: &Path, id: &str) -> Result<i32, String> {
    let mut policy = Policy::load(path)?;
    let before = policy.shares.len();
    policy.shares.retain(|s| s.id != id);
    if policy.shares.len() == before {
        return Err(format!("fx session {id} is not shared"));
    }
    policy.save(path)?;
    println!("Stopped sharing fx session {id}.");
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_names_are_short_plain_words() {
        assert!(valid_folder_name("app"));
        assert!(valid_folder_name("my-app_2.0"));
        assert!(!valid_folder_name(""));
        assert!(!valid_folder_name("../etc"));
        assert!(!valid_folder_name("a/b"));
        assert!(!valid_folder_name(&"x".repeat(41)));
    }

    #[test]
    fn only_tested_agents_are_known() {
        assert!(known_agent("fx"));
        assert!(known_agent("claude"));
        assert!(known_agent("codex"));
        assert!(known_agent("opencode"));
        assert!(!known_agent("nope"));
        assert!(!known_agent("fx --yolo"));
    }

    #[test]
    fn the_connect_url_refuses_cleartext_off_this_computer() {
        let mut env = BTreeMap::new();
        assert_eq!(
            connect_url(&env, DEFAULT_API_BASE).unwrap(),
            "wss://anyrouter.dev/api/v1/machines/connect"
        );
        assert_eq!(
            connect_url(&env, "http://127.0.0.1:9/api/v1").unwrap(),
            "ws://127.0.0.1:9/api/v1/machines/connect"
        );
        for (url, ok) in [
            ("ws://127.0.0.1:9/x", true),
            ("ws://[::1]:9/x", true),
            ("ws://example.com/x", false),
            ("ws://127.0.0.1.evil.com/x", false),
            ("ws://127.0.0.1:9@evil.com/x", false),
            ("wss://127.0.0.1@evil.com/x", false),
        ] {
            env.insert(URL_ENV.into(), url.into());
            assert_eq!(connect_url(&env, DEFAULT_API_BASE).is_ok(), ok, "{url}");
        }
    }

    #[test]
    fn a_token_must_be_a_machine_token() {
        let mut env = BTreeMap::new();
        let policy = Policy::default();
        env.insert(TOKEN_ENV.into(), "sk-ar-v1-abc".into());
        assert_eq!(token_from(&policy, &env), None);
        env.insert(TOKEN_ENV.into(), "mt_abcdef".into());
        assert_eq!(token_from(&policy, &env).as_deref(), Some("mt_abcdef"));
        assert_eq!(mask_token("mt_abcdef"), "mt_…cdef");
    }

    #[test]
    fn the_policy_round_trips_and_is_private() {
        let dir = crate::test_dir::TestDir::new("machine-policy");
        let path = dir.join("machine.json");
        let real = dir.join("proj");
        std::fs::create_dir_all(&real).unwrap();
        allow(&path, "proj", real.to_str().unwrap(), &["fx"]).unwrap();
        let p = Policy::load(&path).unwrap();
        assert_eq!(p.folders.len(), 1);
        assert_eq!(p.folders[0].path, std::fs::canonicalize(&real).unwrap());
        assert_eq!(p.folders[0].agents, vec!["fx".to_string()]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(allow(&path, "x", real.to_str().unwrap(), &["claude"]).is_ok());
        assert!(allow(&path, "x", real.to_str().unwrap(), &["nope"]).is_err());
        deny(&path, "proj").unwrap();
        let left = Policy::load(&path).unwrap();
        assert_eq!(left.folders.len(), 1);
        assert_eq!(left.folders[0].name, "x");
        assert_eq!(left.folders[0].agents, vec!["claude".to_string()]);
        assert!(allow(&path, "x", real.to_str().unwrap(), &["fx", "fx"]).is_ok());
        assert_eq!(
            Policy::load(&path).unwrap().folders[0].agents,
            vec!["fx".to_string()]
        );
    }

    #[test]
    fn control_commands_need_a_running_daemon_or_their_arguments() {
        let dir = crate::test_dir::TestDir::new("machine-ctl");
        let env = BTreeMap::from([("ANYROUTER_HOME".into(), dir.display().to_string())]);
        let parsed = crate::parse::parse_cli_args(["machine", "sessions"]).unwrap();
        let err = run(&parsed, &env).unwrap_err();
        assert!(err.contains("not running"), "{err}");
        let parsed = crate::parse::parse_cli_args(["machine", "send", "ms_x"]).unwrap();
        let err = run(&parsed, &env).unwrap_err();
        assert!(err.contains("Usage"), "{err}");
        let parsed = crate::parse::parse_cli_args(["machine", "output", "ms_x", "nope"]).unwrap();
        let err = run(&parsed, &env).unwrap_err();
        assert!(err.contains("not a number"), "{err}");
    }
}
