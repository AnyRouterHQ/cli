//! How each coding agent is started. The cloud names an agent; it never sends
//! a path, a flag or an environment variable. Every entry here is read-only:
//! fx asks, Claude Code is put in plan mode, Codex in its read-only mode, and
//! opencode is started without `--auto`. The client still rejects every
//! permission request, and the sandbox still confines the process.

use std::collections::BTreeMap;

use serde_json::{json, Value};

pub(crate) struct Adapter {
    pub name: &'static str,
    /// Arguments after the binary. Fixed here.
    pub args: &'static [&'static str],
    /// ACP `session/set_mode` sent before the first prompt. `None` means the
    /// argv is the lock (fx's `--ask`, opencode without `--auto`).
    pub mode: Option<&'static str>,
    /// When the ACP server is not the agent itself.
    pub acp_bin: Option<&'static str>,
    /// Env var that receives the real agent binary for an ACP adapter.
    pub agent_env: Option<&'static str>,
}

pub(crate) const ADAPTERS: &[Adapter] = &[
    Adapter {
        name: "fx",
        args: &["acp", "--ask"],
        mode: None,
        acp_bin: None,
        agent_env: None,
    },
    Adapter {
        name: "claude",
        args: &[],
        mode: Some("plan"),
        acp_bin: Some("claude-agent-acp"),
        agent_env: Some("CLAUDE_CODE_EXECUTABLE"),
    },
    Adapter {
        name: "codex",
        args: &[],
        mode: Some("read-only"),
        acp_bin: Some("codex-acp"),
        agent_env: Some("CODEX_PATH"),
    },
    Adapter {
        name: "opencode",
        args: &["acp"],
        mode: None,
        acp_bin: None,
        agent_env: None,
    },
];

pub(crate) fn get(name: &str) -> Option<&'static Adapter> {
    ADAPTERS.iter().find(|a| a.name == name)
}

pub(crate) fn names() -> Vec<&'static str> {
    ADAPTERS.iter().map(|a| a.name).collect()
}

/// Extra locks that are not argv. Codex merges `sandbox_mode` into the config
/// the adapter already reads, and names the read-only mode up front.
pub(crate) fn lock(agent: &str, env: &mut BTreeMap<String, String>) {
    if agent != "codex" {
        return;
    }
    env.insert("INITIAL_AGENT_MODE".into(), "read-only".into());
    let mut config: Value = env
        .get("CODEX_CONFIG")
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| json!({}));
    config["sandbox_mode"] = json!("read-only");
    if let Ok(text) = serde_json::to_string(&config) {
        env.insert("CODEX_CONFIG".into(), text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_adapter_is_read_only() {
        let mut seen = Vec::new();
        for a in ADAPTERS {
            seen.push(a.name);
            let blob = format!("{} {}", a.args.join(" "), a.mode.unwrap_or(""));
            for bad in [
                "--auto",
                "--yolo",
                "full-access",
                "bypass",
                "danger",
                "acceptEdits",
                "workspace-write",
            ] {
                assert!(!blob.contains(bad), "{} includes {bad}", a.name);
            }
            match a.name {
                "fx" => assert_eq!(a.args, &["acp", "--ask"]),
                "claude" => {
                    assert_eq!(a.mode, Some("plan"));
                    assert_eq!(a.acp_bin, Some("claude-agent-acp"));
                }
                "codex" => {
                    assert_eq!(a.mode, Some("read-only"));
                    assert_eq!(a.acp_bin, Some("codex-acp"));
                }
                "opencode" => {
                    assert_eq!(a.args, &["acp"]);
                    assert!(a.mode.is_none());
                }
                other => panic!("untested adapter {other}"),
            }
        }
        assert_eq!(seen, ["fx", "claude", "codex", "opencode"]);
    }

    #[test]
    fn codex_is_locked_to_its_read_only_sandbox() {
        let mut env = BTreeMap::from([("CODEX_CONFIG".into(), r#"{"model":"m"}"#.into())]);
        lock("codex", &mut env);
        assert_eq!(env["INITIAL_AGENT_MODE"], "read-only");
        let config: Value = serde_json::from_str(&env["CODEX_CONFIG"]).unwrap();
        assert_eq!(config["sandbox_mode"], "read-only");
        assert_eq!(config["model"], "m");
        let mut other = BTreeMap::new();
        lock("opencode", &mut other);
        assert!(other.is_empty());
    }
}
