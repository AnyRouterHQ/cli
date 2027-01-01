//! Shares: let the machines tools read an fx session that was started on
//! this computer, outside `anyr machine`.
//!
//! A running fx cannot be joined: it takes no second client, and a resume
//! while it runs is refused. What can be done safely is to read the turns it
//! saved, so a share is read-only. Nothing is shared until a command typed
//! here names one session id and an expiry; the cloud cannot list the rest.
//! Before the share is saved, and again on every read, the session must
//! belong to a folder shared with fx, found by `fx sessions` run in that
//! folder, with a workspace root inside it. Only turns saved after the share
//! are read unless it was made with `--history`. A send is refused, because
//! that session was not started under these rules and may approve on its
//! own. Stop ends the share and leaves the session alone.

use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::{Folder, Policy};

/// What a share id looks like to the cloud: `sh_` and the fx session id.
pub(crate) const PREFIX: &str = "sh_";
/// The longest share a command may ask for.
pub(crate) const MAX_EXPIRY: Duration = Duration::from_secs(24 * 3600);
const MAX_ID: usize = 60;
/// Pages of `fx sessions` (100 each) searched for a session.
const MAX_PAGES: usize = 10;
/// One fx run may take this long.
const FX_LIMIT: Duration = Duration::from_secs(4);
/// All the fx runs of one read end well inside the cloud's 10 s call timeout.
const READ_LIMIT: Duration = Duration::from_secs(6);
const MAX_CURSOR: usize = 200;
const MAX_OUTPUT: usize = 8 << 20;
const MAX_TEXT: usize = 4_000;

/// One shared session, as saved in `machine.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Share {
    pub agent: String,
    pub id: String,
    pub folder: String,
    pub expires_ms: u64,
    /// Turns before this index are not read.
    pub from: u64,
}

impl Share {
    pub(crate) fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            agent: v["agent"].as_str()?.to_string(),
            id: v["id"].as_str().filter(|s| valid_id(s))?.to_string(),
            folder: v["folder"].as_str()?.to_string(),
            expires_ms: v["expires"].as_u64()?,
            from: v["from"].as_u64().unwrap_or(0),
        })
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({
            "agent": self.agent, "id": self.id, "folder": self.folder,
            "expires": self.expires_ms, "from": self.from,
        })
    }

    pub(crate) fn expired(&self, now: u64) -> bool {
        now >= self.expires_ms
    }

    /// The row a task list shows for this share.
    pub(crate) fn summary(&self) -> Value {
        json!({
            "sessionId": format!("{PREFIX}{}", self.id), "agent": self.agent,
            "folder": self.folder, "state": "shared", "readOnly": true,
            "expiresAt": self.expires_ms,
        })
    }
}

pub(crate) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && !id.starts_with('-')
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `30m`, `2h` or `1d`, at most [`MAX_EXPIRY`].
pub(crate) fn parse_expiry(s: &str) -> Result<Duration, String> {
    let bad = || {
        format!(
            "expiry \"{s}\" must be minutes, hours or a day, such as 30m, 2h or 1d, at most 24h"
        )
    };
    let Some(unit) = s.chars().last() else {
        return Err(bad());
    };
    let n = &s[..s.len() - unit.len_utf8()];
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let n: u64 = n.parse().map_err(|_| bad())?;
    let secs = match unit {
        'm' => n.checked_mul(60),
        'h' => n.checked_mul(3600),
        'd' => n.checked_mul(86_400),
        _ => None,
    }
    .ok_or_else(bad)?;
    let d = Duration::from_secs(secs);
    if d.is_zero() || d > MAX_EXPIRY {
        return Err(bad());
    }
    Ok(d)
}

/// Run fx with these arguments in `dir`, and parse what it prints. fx runs
/// as you, outside the sandbox: it only reads its own saved sessions.
fn fx_json(dir: &Path, args: &[&str], until: Instant) -> Result<Value, String> {
    let slow = || "fx took too long to answer".to_string();
    if Instant::now() >= until {
        return Err(slow());
    }
    let mut child = Command::new("fx")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not run fx: {e}"))?;
    let mut out = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut out).take(MAX_OUTPUT as u64).read_to_end(&mut buf);
        buf
    });
    let deadline = (Instant::now() + FX_LIMIT).min(until);
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("fx: {e}"))? {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(slow());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let buf = reader.join().unwrap_or_default();
    let v: Value = serde_json::from_slice(&buf)
        .map_err(|_| "fx did not print JSON it can read".to_string())?;
    if !status.success() || v["error"].is_string() {
        let why = v["error"].as_str().unwrap_or("it failed");
        return Err(format!("fx could not read it: {why}"));
    }
    Ok(v)
}

/// A cursor fx printed, before it goes back to fx as an argument.
fn valid_cursor(c: &str) -> bool {
    !c.is_empty()
        && !c.starts_with('-')
        && c.len() <= MAX_CURSOR
        && c.bytes().all(|b| b.is_ascii_graphic())
}

/// Find session `id` among the sessions fx lists for this folder, and check
/// its workspace root is inside it.
fn belongs(folder: &Folder, id: &str, until: Instant) -> Result<Value, String> {
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_PAGES {
        let mut args = vec!["sessions", "--json", "--limit", "100"];
        if let Some(c) = cursor.as_deref() {
            args.extend(["--cursor", c]);
        }
        let page = fx_json(&folder.path, &args, until)?;
        let sessions = page["sessions"].as_array().cloned().unwrap_or_default();
        if let Some(s) = sessions.iter().find(|s| s["id"] == id) {
            let root = s["workspace_root"].as_str().unwrap_or("");
            let real = std::fs::canonicalize(root)
                .map_err(|_| format!("session {id} works in a folder that is no longer there"))?;
            if !real.starts_with(&folder.path) {
                return Err(format!(
                    "session {id} works outside the shared folder \"{}\"",
                    folder.name
                ));
            }
            return Ok(s.clone());
        }
        match page["next_cursor"].as_str() {
            Some(c) if page["has_more"] == true && valid_cursor(c) => cursor = Some(c.to_string()),
            _ => break,
        }
    }
    Err(format!(
        "fx has no session {id} in the shared folder \"{}\"",
        folder.name
    ))
}

/// The folders shared with fx.
fn fx_folders(policy: &Policy) -> Vec<&Folder> {
    policy
        .folders
        .iter()
        .filter(|f| f.agents.iter().any(|a| a == "fx"))
        .collect()
}

/// `anyr machine share`: check the session and return the share to save.
pub(crate) fn make(
    policy: &Policy,
    id: &str,
    expiry: Duration,
    history: bool,
) -> Result<Share, String> {
    if !valid_id(id) {
        return Err(crate::exit::tag(
            crate::exit::USAGE,
            format!("session id \"{id}\" must be 1 to {MAX_ID} letters, digits, '-' or '_', and not start with '-'"),
        ));
    }
    let folders = fx_folders(policy);
    if folders.is_empty() {
        return Err(
            "no folder is shared with fx. Share one first: anyr machine allow <name> <path> fx"
                .to_string(),
        );
    }
    // Each fx run has its own limit; this one never ends them sooner.
    let until = Instant::now() + FX_LIMIT * (MAX_PAGES as u32 + 1);
    let mut why = Vec::new();
    for folder in folders {
        match belongs(folder, id, until) {
            Ok(s) => {
                let from = match (history, s["history_len"].as_u64()) {
                    (true, _) => 0,
                    (false, Some(n)) => n,
                    // Reading from 0 would show the turns before the share.
                    (false, None) => {
                        return Err(format!(
                            "fx did not say how many turns session {id} has saved. Share it with --history to let your tools read all of them"
                        ))
                    }
                };
                return Ok(Share {
                    agent: "fx".to_string(),
                    id: id.to_string(),
                    folder: folder.name.clone(),
                    expires_ms: now_ms() + expiry.as_millis() as u64,
                    from,
                });
            }
            Err(e) => why.push(e),
        }
    }
    Err(why.join("; "))
}

/// Whether a caller stopped this share (its id and expiry are in `ended`).
fn stopped(s: &Share, ended: &[(String, u64)]) -> bool {
    ended
        .iter()
        .any(|(id, exp)| *id == s.id && *exp == s.expires_ms)
}

/// The share behind a cloud session id, if it is live and not stopped.
pub(crate) fn find<'a>(
    policy: &'a Policy,
    session_id: &str,
    ended: &[(String, u64)],
) -> Option<&'a Share> {
    let id = session_id.strip_prefix(PREFIX)?;
    let now = now_ms();
    policy
        .shares
        .iter()
        .find(|s| s.id == id && !s.expired(now) && !stopped(s, ended))
}

/// Shares a task list shows: live ones in folders still shared with fx.
pub(crate) fn listed(policy: &Policy, ended: &[(String, u64)]) -> Vec<Value> {
    let now = now_ms();
    policy
        .shares
        .iter()
        .filter(|s| !s.expired(now) && !stopped(s, ended))
        .filter(|s| {
            policy
                .folder(&s.folder)
                .is_some_and(|f| f.agents.iter().any(|a| a == &s.agent))
        })
        .map(Share::summary)
        .collect()
}

fn cap(s: &str) -> String {
    if s.len() <= MAX_TEXT {
        return s.to_string();
    }
    let mut at = MAX_TEXT;
    while !s.is_char_boundary(at) {
        at -= 1;
    }
    format!("{}…", &s[..at])
}

/// The saved turns from index `from`, as numbered events: each turn gives
/// the prompt, the tools it finished and the reply, numbered from its index
/// so a cursor stays good as turns are added.
pub(crate) fn events(history: &[Value], from: u64) -> Vec<Value> {
    let mut out = Vec::new();
    for (i, turn) in history.iter().enumerate().skip(from as usize) {
        let base = (i as u64 - from) * 3;
        let user = turn["user"]["text"]
            .as_str()
            .or_else(|| turn["user"].as_str())
            .unwrap_or("");
        if !user.is_empty() {
            out.push(
                json!({ "seq": base + 1, "kind": "message", "role": "user", "text": cap(user) }),
            );
        }
        let tools: Vec<&str> = turn["completed_tool_names"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        if !tools.is_empty() {
            out.push(json!({ "seq": base + 2, "kind": "tool", "title": cap(&tools.join(", ")) }));
        }
        if let Some(reply) = turn["assistant"].as_str().filter(|s| !s.is_empty()) {
            out.push(json!({ "seq": base + 3, "kind": "message", "text": cap(reply) }));
        }
    }
    out
}

/// `session.get` for a share: check it again, then read the saved turns.
pub(crate) fn read(
    policy: &Policy,
    share: &Share,
    after: u64,
    limit: usize,
) -> Result<Value, (&'static str, String)> {
    let folder = policy
        .folder(&share.folder)
        .filter(|f| f.agents.iter().any(|a| a == &share.agent))
        .ok_or((
            "not_allowed",
            format!(
                "the folder \"{}\" is no longer shared with fx",
                share.folder
            ),
        ))?;
    let until = Instant::now() + READ_LIMIT;
    // fx's own words can name local paths: the caller gets a plain reason,
    // the daemon's output the detail.
    belongs(folder, &share.id, until).map_err(|e| {
        eprintln!("Share {PREFIX}{}: {e}", share.id);
        (
            "not_allowed",
            format!(
                "session {} is no longer in the shared folder \"{}\"",
                share.id, share.folder
            ),
        )
    })?;
    let v = fx_json(
        &folder.path,
        &["session", "--id", &share.id, "--json"],
        until,
    )
    .map_err(|e| {
        eprintln!("Share {PREFIX}{}: {e}", share.id);
        ("agent", "fx could not read the session".to_string())
    })?;
    if v["id"] != share.id.as_str() {
        return Err(("agent", "fx could not read the session".to_string()));
    }
    let history = v["history"].as_array().cloned().unwrap_or_default();
    let all = events(&history, share.from);
    let page: Vec<Value> = all
        .iter()
        .filter(|e| e["seq"].as_u64().unwrap_or(0) > after)
        .take(limit)
        .cloned()
        .collect();
    let next = page.last().and_then(|e| e["seq"].as_u64()).unwrap_or(after);
    let more = all.last().and_then(|e| e["seq"].as_u64()).unwrap_or(0) > next;
    let mut out = share.summary();
    out["events"] = json!(page);
    out["next"] = json!(next);
    out["more"] = json!(more);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_takes_minutes_hours_or_a_day_up_to_24_hours() {
        assert_eq!(parse_expiry("30m").unwrap(), Duration::from_secs(1800));
        assert_eq!(parse_expiry("2h").unwrap(), Duration::from_secs(7200));
        assert_eq!(parse_expiry("1d").unwrap(), MAX_EXPIRY);
        for bad in [
            "",
            "0m",
            "25h",
            "2d",
            "h",
            "10",
            "-1h",
            "1.5h",
            "99999999999999999999h",
            "+1h",
            "2é",
        ] {
            assert!(parse_expiry(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn events_start_at_the_share_and_keep_their_numbers() {
        let turn = |u: &str, a: &str| json!({ "user": { "text": u }, "assistant": a, "completed_tool_names": ["read"] });
        let history = vec![
            turn("old", "before"),
            turn("new", "after"),
            turn("next", "later"),
        ];
        let ev = events(&history, 1);
        assert_eq!(ev[0]["text"], "new", "turns before the share are not read");
        assert_eq!(ev[0]["seq"], 1);
        assert_eq!(ev.len(), 6);
        let longer = events(&[history.clone(), vec![turn("more", "x")]].concat(), 1);
        assert_eq!(
            longer[..6],
            ev[..],
            "a later read keeps the earlier numbers"
        );
        assert_eq!(events(&history, 0)[0]["text"], "old");
    }

    #[test]
    fn a_share_reads_back_and_expires() {
        let s = Share {
            agent: "fx".into(),
            id: "ab-C_1".into(),
            folder: "app".into(),
            expires_ms: 1_000,
            from: 2,
        };
        assert_eq!(Share::from_json(&s.to_json()), Some(s.clone()));
        assert!(s.expired(1_000) && !s.expired(999));
        assert!(Share::from_json(
            &json!({ "agent": "fx", "id": "../x", "folder": "a", "expires": 1 })
        )
        .is_none());
    }
}
