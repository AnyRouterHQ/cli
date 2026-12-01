use std::collections::BTreeMap;
use std::path::Path;

use crate::http::{fetch_credits, fetch_me};
use crate::key::{load_config_if_present, mask_api_key, resolve_api_key, resolve_base_url};
use crate::parse::{get_string_flag, ParsedArgs};
use crate::spawn::{display_model_id, session_model_label};
use crate::term;

use crate::cmd::account::run_account_use;

use crate::cmd::dispatch::{config_path, hint, tui_wants_dump};

pub(crate) fn print_config_status(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    path: &Path,
) -> Result<(), String> {
    let cfg = load_config_if_present(path).unwrap_or_default();
    let profile = cfg.profiles.get(&cfg.active_profile);
    let key = resolve_api_key(&parsed.flags, env, profile);
    let base = resolve_base_url(&parsed.flags, profile);
    // Account and credits cost two network calls; a pipe or script gets the
    // local settings at once unless it asks with --verbose.
    let online = term::is_interactive() || parsed.flag_true("verbose");
    let key_online = key.as_deref().filter(|_| online);
    let me = key_online.and_then(|k| fetch_me(&base, k).ok());
    let credits_res = key_online.map(|k| fetch_credits(&base, k));
    let restricted = matches!(&credits_res, Some(Err(e)) if e.contains(crate::http::SCOPE_ERROR));
    let credits = credits_res.and_then(Result::ok);
    let account = me
        .as_ref()
        .map(|m| m.display_label())
        .unwrap_or_else(|| cfg.active_profile.clone());
    let extra_email = me
        .as_ref()
        .and_then(|m| m.email.as_deref())
        .filter(|e| !account.contains(e))
        .unwrap_or("");
    let account_value = if extra_email.is_empty() {
        account
    } else {
        format!("{account}  {extra_email}")
    };
    let model = session_model_label(
        profile
            .map(|p| p.default_model())
            .unwrap_or(crate::config::DEFAULT_MODEL),
    );
    let agent = cfg.preferred_agent(None).unwrap_or_else(|| "claude".into());
    let credits_value = credits
        .as_ref()
        .and_then(|c| c.get("balance").and_then(|v| v.as_f64()))
        .map(crate::http::format_usd)
        .unwrap_or_else(|| "-".into());
    let bin = crate::help::invoked_bin();
    fn row(label: &str, value: &str) {
        println!("  {}  {value}", term::dim(&format!("{label:<12}")));
    }
    println!();
    row("account", &account_value);
    row("key", &mask_api_key(key.as_deref()));
    println!(
        "  {}  {}",
        term::dim(&format!("{:<12}", "model")),
        term::model_id(&model)
    );
    row(
        "auto",
        profile
            .map(|p| p.pinned_preset())
            .unwrap_or(crate::config::DEFAULT_PRESET),
    );
    row("agent", &agent);
    if online {
        println!(
            "  {}  {}",
            term::dim(&format!("{:<12}", "credits")),
            if restricted {
                term::dim("- (restricted key: no credits scope)")
            } else if credits_value == "-" {
                term::dim("-")
            } else {
                term::ok(&credits_value)
            }
        );
    }
    row("channel", cfg.channel());
    println!(
        "  {}  {}",
        term::dim(&format!("{:<12}", "auto_update")),
        if cfg.auto_update() {
            term::ok("on")
        } else {
            "off".into()
        }
    );
    if let Some(on) = cfg.mcp_auto {
        row("mcp_auto", if on { "on" } else { "off" });
    }
    for (label, value) in crate::cmd::settings::launcher_rows(&cfg) {
        row(&label, &value);
    }
    println!();
    println!(
        "  {}  {}",
        term::dim(&format!("$ {bin} config set launcher.claude.model <id>")),
        term::dim("per-agent settings")
    );
    println!(
        "  {}    {}",
        term::dim(&format!("$ {bin} config get --json")),
        term::dim("for scripts")
    );
    println!(
        "  {}      {}",
        term::dim(&format!("$ {bin} config use work")),
        term::dim("switch account")
    );
    println!(
        "  {}        {}",
        term::dim(&format!("$ {bin} models --pick")),
        term::dim("interactive picker only when asked")
    );
    println!();
    Ok(())
}

pub(crate) fn run_config(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let path = config_path(parsed, env);
    let sub = parsed.passthrough.first().map(String::as_str);
    match sub {
        Some("path") => {
            if parsed.flag_true("json") {
                println!("{}", serde_json::json!({ "path": path.display().to_string() }));
            } else {
                println!("{}", path.display());
            }
            Ok(0)
        }
        Some("use") => {
            let name = parsed
                .passthrough
                .get(1)
                .cloned()
                .ok_or_else(|| hint("Usage: {bin} config use <account>"))?;
            run_account_use(parsed, env, &name)
        }
        #[cfg(feature = "native")]
        Some(verb @ ("edit" | "open")) => crate::cmd::config_file::run(verb, parsed, env),
        Some(verb @ ("set" | "unset")) => crate::cmd::settings::run(verb, parsed, env),
        Some("get") if parsed.passthrough.len() > 1 => {
            crate::cmd::settings::run("get", parsed, env)
        }
        Some("get") => {
            if parsed.flag_true("json") {
                let cfg = load_config_if_present(&path).unwrap_or_default();
                let profile = cfg.profiles.get(&cfg.active_profile);
                let key = resolve_api_key(&parsed.flags, env, profile);
                let (api_key, api_key_source) = match key.as_deref() {
                    None => (serde_json::Value::Null, "none"),
                    Some(k) => {
                        let source = if get_string_flag(&parsed.flags, "key").is_some_and(|f| f.trim() == k) {
                            "flag"
                        } else if profile.and_then(|p| p.api_key.as_deref()).map(str::trim) == Some(k)
                            && env.get("ANYROUTER_API_KEY").map(|e| e.trim()) != Some(k)
                        {
                            "config"
                        } else {
                            "env"
                        };
                        (serde_json::json!(mask_api_key(Some(k))), source)
                    }
                };
                let payload = serde_json::json!({
                    "path": path.display().to_string(),
                    "active_profile": cfg.active_profile,
                    "api_key": api_key,
                    "api_key_source": api_key_source,
                    "default_model": profile.map(|p| display_model_id(p.default_model())),
                    "launcher": crate::cmd::settings::launcher_json(&cfg),
                    "accounts": cfg.profiles.keys().cloned().collect::<Vec<_>>(),
                    "auto_update": cfg.auto_update(),
                    "channel": cfg.channel(),
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".into())
                );
                Ok(0)
            } else {
                print_config_status(parsed, env, &path)?;
                Ok(0)
            }
        }
        None if parsed.flag_true("json") => {
            let mut next = parsed.clone();
            next.passthrough = vec!["get".into()];
            run_config(&next, env)
        }
        None if tui_wants_dump(parsed, env) || parsed.flag_true("pick") => {
            crate::cmd::menu::run_launcher(parsed, env, crate::launcher::Screen::Settings)
        }
        None => {
            print_config_status(parsed, env, &path)?;
            Ok(0)
        }
        Some(other) => Err(hint(&format!(
            "Unknown config command \"{other}\". Try: {{bin}} config · {{bin}} config get|set|unset <key> · {{bin}} config path · {{bin}} config edit|open · {{bin}} config use <account>"
        ))),
    }
}
