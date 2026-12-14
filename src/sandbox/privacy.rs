//! Agent side of privacy mode: which agents are allowed, and the env, config
//! and flags that turn off their telemetry, update, feedback and web traffic.
//! Flags are the second line of defence; the blocked network is the first
//! (see `selftest`).

use std::collections::BTreeMap;

use serde_json::json;

use super::model::PORT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    OpenCode,
}

impl Agent {
    pub fn id(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::OpenCode => "opencode",
        }
    }
}

/// Only agents whose off-switches are verified are allowed in a sandbox.
pub fn parse_agent(raw: &str) -> Result<Agent, String> {
    match raw {
        "claude" | "cc" => Ok(Agent::Claude),
        "opencode" => Ok(Agent::OpenCode),
        other => Err(format!(
            "agent \"{other}\" is not supported in a sandbox yet (its telemetry flags are not verified); use claude or opencode"
        )),
    }
}

/// What to run in the sandbox for one agent.
#[derive(Clone, Debug, PartialEq)]
pub struct LaunchPlan {
    pub argv: Vec<String>,
    pub env: BTreeMap<String, String>,
    /// (path under `$HOME`, content), written before the agent starts.
    pub files: Vec<(String, String)>,
}

/// `served` is the model name the local server answers to; `token` the
/// per-launch bearer token of that server.
pub fn launch_plan(agent: Agent, served: &str, token: &str) -> LaunchPlan {
    let base = format!("http://127.0.0.1:{PORT}");
    let mut env = BTreeMap::new();
    let mut files = Vec::new();
    let argv;
    match agent {
        Agent::Claude => {
            argv = vec!["claude".to_string()];
            let set = |e: &mut BTreeMap<String, String>, k: &str, v: &str| {
                e.insert(k.to_string(), v.to_string());
            };
            set(&mut env, "ANTHROPIC_BASE_URL", &base);
            set(&mut env, "ANTHROPIC_AUTH_TOKEN", token);
            // Every alias slot pinned: background calls must not ask for a model the server lacks.
            for k in [
                "ANTHROPIC_MODEL",
                "ANTHROPIC_DEFAULT_OPUS_MODEL",
                "ANTHROPIC_DEFAULT_SONNET_MODEL",
                "ANTHROPIC_DEFAULT_HAIKU_MODEL",
                "ANTHROPIC_SMALL_FAST_MODEL",
            ] {
                set(&mut env, k, served);
            }
            for k in [
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC",
                "DISABLE_TELEMETRY",
                "DISABLE_ERROR_REPORTING",
                "DISABLE_AUTOUPDATER",
                "CLAUDE_CODE_DISABLE_FEEDBACK_SURVEY",
                "CLAUDE_CODE_DISABLE_FEATURE_FLAGS",
                "CLAUDE_CODE_DISABLE_TERMINAL_TITLE",
                "CLAUDE_CODE_DISABLE_OFFICIAL_MARKETPLACE_AUTOINSTALL",
                "DO_NOT_TRACK",
            ] {
                set(&mut env, k, "1");
            }
            files.push((
                ".claude/settings.json".to_string(),
                json!({"permissions": {"deny": ["WebFetch", "WebSearch"]}}).to_string(),
            ));
        }
        Agent::OpenCode => {
            argv = vec!["opencode".to_string()];
            let model = format!("local/{served}");
            let cfg = json!({
                "$schema": "https://opencode.ai/config.json",
                "autoupdate": false,
                "share": "disabled",
                "enabled_providers": ["local"],
                "model": model,
                "small_model": model,
                "provider": {"local": {
                    "npm": "@ai-sdk/openai-compatible",
                    "name": "local",
                    "options": {"baseURL": format!("{base}/v1"), "apiKey": token},
                    "models": {served: {"name": served}},
                }},
            });
            env.insert("OPENCODE_CONFIG_CONTENT".into(), cfg.to_string());
            env.insert("OPENCODE_DISABLE_AUTOUPDATE".into(), "1".into());
            env.insert("DO_NOT_TRACK".into(), "1".into());
        }
    }
    LaunchPlan { argv, env, files }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_verified_agents_are_allowed() {
        assert_eq!(parse_agent("claude").unwrap(), Agent::Claude);
        assert_eq!(parse_agent("opencode").unwrap(), Agent::OpenCode);
        assert!(parse_agent("codex").unwrap_err().contains("not supported"));
        assert!(parse_agent("aider").unwrap_err().contains("not supported"));
    }

    #[test]
    fn claude_points_only_at_the_local_model_and_mutes_traffic() {
        let p = launch_plan(Agent::Claude, "qwen", "tok");
        assert_eq!(p.env["ANTHROPIC_BASE_URL"], "http://127.0.0.1:8000");
        assert_eq!(p.env["ANTHROPIC_AUTH_TOKEN"], "tok");
        assert!(!p.env.contains_key("ANTHROPIC_API_KEY"));
        for k in [
            "ANTHROPIC_MODEL",
            "ANTHROPIC_DEFAULT_OPUS_MODEL",
            "ANTHROPIC_DEFAULT_SONNET_MODEL",
            "ANTHROPIC_DEFAULT_HAIKU_MODEL",
            "ANTHROPIC_SMALL_FAST_MODEL",
        ] {
            assert_eq!(p.env[k], "qwen", "{k}");
        }
        assert_eq!(p.env["CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC"], "1");
        assert_eq!(p.env["DISABLE_TELEMETRY"], "1");
        assert_eq!(p.env["DISABLE_AUTOUPDATER"], "1");
        assert!(p.files[0].1.contains("WebFetch"));
        assert!(p.env.keys().all(|k| !k.contains("ANYROUTER")));
    }

    #[test]
    fn opencode_uses_one_local_provider_for_both_models() {
        let p = launch_plan(Agent::OpenCode, "qwen", "tok");
        let cfg: serde_json::Value =
            serde_json::from_str(&p.env["OPENCODE_CONFIG_CONTENT"]).unwrap();
        assert_eq!(cfg["model"], "local/qwen");
        assert_eq!(cfg["small_model"], "local/qwen");
        assert_eq!(cfg["enabled_providers"], json!(["local"]));
        assert_eq!(cfg["share"], "disabled");
        assert_eq!(
            cfg["provider"]["local"]["options"]["baseURL"],
            "http://127.0.0.1:8000/v1"
        );
    }
}
