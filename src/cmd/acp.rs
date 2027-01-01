//! `anyr acp [agent]`: an agent over ACP (Agent Client Protocol) on stdin and
//! stdout, for T3 Code, Zed and other clients. It starts the agent's own ACP
//! server or the published adapter with the AnyRouter environment.

use std::collections::BTreeMap;

use serde_json::json;

use crate::cmd::dispatch::{canonical_command, config_path, USAGE};
use crate::config::load_config;
use crate::hosted::{agent_path, exec, session, Session};
use crate::install::{find_on_path, resolve_executable};
use crate::parse::{get_string_flag, ParsedArgs};
use crate::spawn::{display_model_id, env_command_path, render_dry_run};

const AGENTS: &[&str] = &["claude", "codex", "opencode"];

/// A published ACP adapter: (its command, its npm package at a tested version,
/// the variable that names the agent it drives).
fn adapter(agent: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match agent {
        "claude" => Some((
            "claude-agent-acp",
            "@agentclientprotocol/claude-agent-acp@0.119.2",
            "CLAUDE_CODE_EXECUTABLE",
        )),
        "codex" => Some((
            "codex-acp",
            "@agentclientprotocol/codex-acp@2.18.0",
            "CODEX_PATH",
        )),
        _ => None,
    }
}

/// The codex adapter takes its provider as JSON, not as `-c` switches.
fn codex_config(session: &Session) -> String {
    let mut config = json!({
        "model": display_model_id(&session.model),
        "model_provider": "anyrouter",
        "model_providers": { "anyrouter": {
            "name": "AnyRouter",
            "base_url": session.env.get("OPENAI_BASE_URL"),
            "env_key": "OPENAI_API_KEY",
            "wire_api": "responses",
            "requires_openai_auth": false,
            "http_headers": {
                "X-AnyRouter-Source": "codex",
                "X-AnyRouter-Title": "Codex via anyr CLI",
            },
        }},
    });
    if let Some(n) = session.context_window.filter(|n| *n > 0) {
        config["model_context_window"] = n.into();
    }
    config.to_string()
}

pub(crate) fn run_acp(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<i32, String> {
    let raw_from = parsed.raw_from.unwrap_or(parsed.passthrough.len());
    let (words, extra) = parsed.passthrough.split_at(raw_from);
    let agent = match words {
        [] => load_config(&config_path(parsed, env))?
            .and_then(|c| c.last_tool)
            .filter(|t| AGENTS.contains(&t.as_str()))
            .unwrap_or_else(|| "claude".into()),
        [one] if AGENTS.contains(&canonical_command(one)) => canonical_command(one).to_string(),
        _ => {
            return Err(format!(
                "{USAGE}Usage: {} acp [{}] [--model <id>]",
                crate::help::invoked_bin(),
                AGENTS.join("|")
            ))
        }
    };
    let mut session = session(&agent, parsed, env)?;
    let own_command = get_string_flag(&parsed.flags, "command-path");
    let (command, mut args) = match adapter(&agent) {
        None => {
            let command = match own_command {
                Some(path) => path,
                None => agent_path(&agent, &session.command, env)?,
            };
            // The model is in the inline config; `acp` takes no `--model`.
            (command, vec!["acp".to_string()])
        }
        Some((name, package, agent_env)) => {
            if agent == "codex" {
                let config = codex_config(&session);
                session.env.insert("CODEX_CONFIG".into(), config);
                session
                    .env
                    .insert("MODEL_PROVIDER".into(), "anyrouter".into());
            }
            let agent_command =
                env_command_path(&agent, env).unwrap_or_else(|| session.command.clone());
            let installed = resolve_executable(&agent_command);
            if let Some(path) = &installed {
                session.env.insert(agent_env.into(), path.clone());
            }
            match own_command.or_else(|| find_on_path(name)) {
                Some(path) => (path, Vec::new()),
                None => {
                    let package_args = vec!["-y".to_string(), package.to_string()];
                    match find_on_path("npx") {
                        Some(npx) => {
                            if installed.is_some() {
                                // The agent is here already, so skip the copy that the
                                // adapter would download as an optional dependency.
                                session
                                    .env
                                    .insert("npm_config_omit".into(), "optional".into());
                            }
                            (npx, package_args)
                        }
                        // A dry-run only prints the command. It must not fail
                        // because this machine has no Node.
                        None if parsed.flag_true("dry-run") => ("npx".into(), package_args),
                        None => {
                            return Err(crate::exit::tag(
                                crate::exit::AGENT_NOT_INSTALLED,
                                format!(
                                    "\"{name}\" is not on PATH and neither is npx; install Node.js, then run `npm install -g {package}`"
                                ),
                            ));
                        }
                    }
                }
            }
        }
    };
    args.extend_from_slice(extra);
    if parsed.flag_true("dry-run") {
        println!("{}", render_dry_run(&command, &args, &session.env));
        return Ok(0);
    }
    Ok(exec(&command, &args, &session.env))
}
