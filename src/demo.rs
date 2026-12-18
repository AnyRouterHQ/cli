//! WASM dry-run: real help, parse, and dry-run from this crate (size benches).
//! Network, spawn, and device login stay native-only.

use std::collections::BTreeMap;

use crate::help::{command_help, display_bin, root_help, set_invoked_bin};
use crate::http::{format_models_list, format_usage_report, CatalogModel};
use crate::key::mask_api_key;
use crate::parse::{get_string_flag, parse_cli_args};
use crate::spawn::{
    build_tool_env, canonical_tool, default_profile_for_env, model_args_for, normalize_effort,
    provider_args_for, render_dry_run, resolve_tool, BuildToolEnvInput,
};
use crate::VERSION;

const DEMO_HINT: &str =
    "\n(browser demo — install the native CLI: curl -fsSL https://anyrouter.dev/cli.sh | bash)\n";

pub fn run_demo(line: &str) -> String {
    let tokens = tokenize(line);
    set_invoked_bin(invocation_bin(&tokens));
    let argv = strip_wrapper(tokens);
    match demo_argv(argv) {
        Ok(out) => out,
        Err(err) => format!("{err}\n"),
    }
}

fn invocation_bin(tokens: &[String]) -> String {
    if tokens.first().map(String::as_str) == Some("npx") {
        return "npx @anyr/cli".into();
    }
    tokens
        .first()
        .map(|s| display_bin(s))
        .unwrap_or_else(|| "anyr".into())
}

fn tokenize(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in line.chars() {
        match quote {
            Some(q) if ch == q => quote = None,
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn strip_wrapper(mut argv: Vec<String>) -> Vec<String> {
    if argv.first().map(String::as_str) == Some("npx") {
        argv.remove(0);
        if matches!(
            argv.first().map(String::as_str),
            Some("@anyr/cli" | "anyr" | "anyrouter")
        ) {
            argv.remove(0);
        }
    } else if let Some(first) = argv.first() {
        let name = std::path::Path::new(first)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(first);
        if matches!(name, "anyr" | "anyrouter" | "ar" | "cli") {
            argv.remove(0);
        }
    }
    argv
}

fn demo_argv(argv: Vec<String>) -> Result<String, String> {
    if argv.is_empty()
        || argv.iter().any(|a| a == "--help" || a == "-h") && argv.len() == 1
        || argv.first().map(String::as_str) == Some("help")
    {
        return Ok(root_help());
    }
    if argv.first().map(String::as_str) == Some("--version")
        || argv.first().map(String::as_str) == Some("-v")
    {
        return Ok(format!("{VERSION}\n"));
    }
    let parsed = parse_cli_args(&argv)?;
    let command = canonical_tool(&parsed.command);
    if parsed.flag_true("help")
        || parsed
            .passthrough
            .iter()
            .any(|a| a == "-h" || a == "--help")
        || command == "help"
    {
        return Ok(command_help(&parsed.command)
            .unwrap_or_else(root_help)
            .to_string());
    }
    match command {
        c if crate::registry::LAUNCHERS.contains(&c) => demo_launch(command, &parsed),
        "models" => Ok(demo_models(parsed.flag_true("json"))),
        "usage" => Ok(demo_usage(parsed.flag_true("json"))),
        "whoami" | "status" => Ok(demo_whoami()),
        "login" | "setup" => Ok(format!(
            "{}\nDevice login and key storage run in the native CLI.\n  {} login --device\n  {} login --key sk-ar-…\n{DEMO_HINT}",
            command_help(command).unwrap_or_default(),
            crate::help::invoked_bin(),
            crate::help::invoked_bin()
        )),
        "upgrade" | "update" => Ok(format!(
            "{} upgrade checks GitHub Releases (AnyRouterHQ/cli) on the native binary.\n{DEMO_HINT}",
            crate::help::invoked_bin()
        )),
        _ => {
            if let Some(help) = command_help(command) {
                Ok(format!("{help}{DEMO_HINT}"))
            } else {
                Err(format!(
                    "Unknown command \"{}\". Run \"{} --help\".{DEMO_HINT}",
                    parsed.command,
                    crate::help::invoked_bin()
                ))
            }
        }
    }
}

fn demo_launch(tool: &str, parsed: &crate::parse::ParsedArgs) -> Result<String, String> {
    let key = get_string_flag(&parsed.flags, "key").unwrap_or_else(|| "sk-ar-v1-demo-key".into());
    let profile = default_profile_for_env(None, Some(&key));
    let resolved = resolve_tool(None, tool)?;
    let model = get_string_flag(&parsed.flags, "model").unwrap_or_else(|| "auto".into());
    let effort = normalize_effort(get_string_flag(&parsed.flags, "effort").as_deref())?;
    let model_mode = if model == "auto" { "auto" } else { "concrete" };
    let env_map = build_tool_env(BuildToolEnvInput {
        tool_name: tool,
        tool: &resolved,
        profile: &profile,
        api_key: &key,
        model: &model,
        effort: effort.as_deref(),
        context_window: None,
        min_context: None,
        model_map: None,
    });
    let mut args = Vec::new();
    args.extend(provider_args_for(tool, &profile));
    args.extend(model_args_for(tool, &model, model_mode, None));
    let lead: Vec<(&str, Option<String>)> =
        effort.map(|e| ("effort", Some(e))).into_iter().collect();
    let raw_from = parsed.raw_from.unwrap_or(parsed.passthrough.len());
    args.extend(crate::cmd::portable::apply(tool, &lead, &parsed.passthrough, raw_from)?.args);
    let out = render_dry_run(&resolved.command, &args, &env_map);
    Ok(format!(
        "{out}\n\n(dry-run in the browser demo — native `anyr {tool}` spawns the real agent)\n"
    ))
}

fn demo_models(json: bool) -> String {
    let models = [
        CatalogModel {
            id: "anthropic/claude-sonnet-4.6".into(),
            name: Some("Claude Sonnet 4.6".into()),
            owned_by: Some("anthropic".into()),
            context_length: Some(200_000),
            max_completion_tokens: None,
            ..Default::default()
        },
        CatalogModel {
            id: "openai/gpt-5.4-mini".into(),
            name: Some("GPT-5.4 mini".into()),
            owned_by: Some("openai".into()),
            context_length: Some(128_000),
            max_completion_tokens: None,
            ..Default::default()
        },
        CatalogModel {
            id: "z-ai/glm-4.7-flash".into(),
            name: Some("GLM 4.7 Flash".into()),
            owned_by: Some("z-ai".into()),
            context_length: Some(128_000),
            max_completion_tokens: None,
            ..Default::default()
        },
    ];
    let pinned = vec!["anthropic/claude-sonnet-4.6".into()];
    let (stdout, _) = format_models_list(&models, &pinned, Some("@preset/coding-stack"), json);
    format!("{stdout}{DEMO_HINT}")
}

fn demo_usage(json: bool) -> String {
    let credits = serde_json::json!({ "balance": 12.5, "total_usage": 3.2 });
    format!("{}{DEMO_HINT}", format_usage_report(&credits, json))
}

fn demo_whoami() -> String {
    let _env: BTreeMap<String, String> = BTreeMap::new();
    format!(
        "Signed in as Demo User <demo@anyrouter.dev>\n\naccount        default\napi key        {}\ndefault model  anyrouter/auto\n{DEMO_HINT}",
        mask_api_key(Some("sk-ar-v1-demo-key-value"))
    )
}

/// `/v1/auth/cli/device/start` reply as the page needs it: JSON with the
/// code to show, the URL to open and the poll interval.
pub fn device_start_json(body: &str) -> Result<String, String> {
    let s = crate::auth::parse_device_start(body)?;
    Ok(serde_json::json!({
        "device_code": s.device_code,
        "user_code": s.user_code,
        "verification_uri": s.verification_uri,
        "interval": s.interval,
        "expires_in": s.expires_in,
    })
    .to_string())
}

/// One `/v1/auth/cli/device/token` poll as JSON: `state` is pending,
/// slow_down, denied, expired, failed or ready; `key` only when ready.
pub fn device_poll_json(status: u16, body: &str) -> String {
    use crate::auth::DevicePoll;
    let v = match crate::auth::parse_device_token(status, body) {
        DevicePoll::Pending => serde_json::json!({"state": "pending"}),
        DevicePoll::SlowDown => serde_json::json!({"state": "slow_down"}),
        DevicePoll::Denied => serde_json::json!({"state": "denied"}),
        DevicePoll::Expired => serde_json::json!({"state": "expired"}),
        DevicePoll::Failed(m) => serde_json::json!({"state": "failed", "message": m}),
        DevicePoll::Ready(t) => serde_json::json!({"state": "ready", "key": t.api_key}),
    };
    v.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_start_carries_the_code_and_a_url_with_the_code() {
        let out = device_start_json(
            r#"{"device_code":"dc_1","user_code":"ABCD-EFGH","verification_uri":"https://anyrouter.dev/cli/device","interval":5,"expires_in":600}"#,
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["device_code"], "dc_1");
        assert_eq!(
            v["verification_uri"],
            "https://anyrouter.dev/cli/device?code=ABCD-EFGH"
        );
        assert!(device_start_json("{}").unwrap_err().contains("device_code"));
    }

    #[test]
    fn every_poll_outcome_maps_to_one_state_and_only_ready_has_a_key() {
        let state = |s: u16, b: &str| -> serde_json::Value {
            serde_json::from_str(&device_poll_json(s, b)).unwrap()
        };
        assert_eq!(
            state(400, r#"{"error":"authorization_pending"}"#)["state"],
            "pending"
        );
        assert_eq!(state(400, r#"{"error":"slow_down"}"#)["state"], "slow_down");
        assert_eq!(
            state(400, r#"{"error":"access_denied"}"#)["state"],
            "denied"
        );
        assert_eq!(
            state(400, r#"{"error":{"code":"expired_token"}}"#)["state"],
            "expired"
        );
        assert_eq!(state(500, "oops")["state"], "failed");
        let ready = state(200, r#"{"key":"sk-ar-v1-abc"}"#);
        assert_eq!(
            (ready["state"].as_str(), ready["key"].as_str()),
            (Some("ready"), Some("sk-ar-v1-abc"))
        );
        assert!(state(200, "{}").get("key").is_none());
    }

    #[test]
    fn help_is_real_root_help() {
        let out = run_demo("anyr --help");
        assert!(out.contains("anyr claude"), "{out}");
        assert!(out.contains("anyr login"), "{out}");
        assert!(out.contains("point any coding agent"), "{out}");
        assert!(!out.contains("npx @anyr/cli"), "{out}");
    }

    #[test]
    fn help_follows_invoked_name() {
        let ar = run_demo("ar --help");
        assert!(ar.contains("ar claude"), "{ar}");
        assert!(ar.contains("ar login"), "{ar}");
        assert!(!ar.contains("npx @anyr/cli"), "{ar}");

        let npx = run_demo("npx @anyr/cli --help");
        assert!(npx.contains("npx @anyr/cli claude"), "{npx}");
        assert!(npx.contains("npx @anyr/cli login"), "{npx}");
    }

    #[test]
    fn version_matches_crate() {
        assert_eq!(run_demo("anyr --version").trim(), VERSION);
    }

    #[test]
    fn dry_run_redacts_key() {
        let out = run_demo("anyr claude --dry-run --key sk-ar-v1-secret-value");
        assert!(out.contains("ANTHROPIC_BASE_URL"), "{out}");
        assert!(!out.contains("sk-ar-v1-secret-value"), "{out}");
    }

    #[test]
    fn npx_wrapper_is_stripped() {
        let out = run_demo("npx @anyr/cli --version");
        assert_eq!(out.trim(), VERSION);
    }

    #[test]
    fn tokenize_respects_quotes() {
        assert_eq!(
            tokenize(r#"claude --model "z-ai/glm-4.7""#),
            vec!["claude", "--model", "z-ai/glm-4.7"]
        );
    }
}
