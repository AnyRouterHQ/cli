//! Slash commands for the `anyr chat` REPL: `/help`, `/model`, `/reasoning`,
//! `/login`, `/logout`, `/whoami`, `/clear`, `/system`, `/usage`, `/save`,
//! `/copy`, `/footer` and `/exit`.
//!
//! Parsing is pure (`parse`) so the dispatcher and its tests need no terminal.
//! Side effects live in `run`, which may rewrite the `Session`, re-read the
//! config, or print.

use std::collections::BTreeMap;
use std::io::Write;

use serde_json::json;

use crate::config::write_config;
use crate::key::{load_config_if_present, mask_api_key};
use crate::parse::ParsedArgs;
use crate::spawn::REASONING_LEVELS;
use crate::term;

use super::{catalog_model_id, FooterMode, Session};

/// One `/command` and its words. The name is owned because aliases are
/// resolved through a lowercased copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Command<'a> {
    /// Canonical name, without the leading `/`.
    pub name: String,
    /// Everything after the command, split on whitespace.
    pub args: Vec<&'a str>,
}

/// What the REPL should do after a slash command.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// Keep the session going.
    Continue,
    /// Leave the REPL.
    Exit,
    /// Not a slash command: send the line to the model.
    NotACommand,
}

const HELP_LINES: &[(&str, &str)] = &[
    ("/help [cmd]", "This list, or details for one command"),
    ("/model [id]", "Show or switch the model (alias: /m)"),
    ("/models", "Browse the catalog and switch to a pick"),
    (
        "/reasoning [lvl]",
        "Show or set effort: minimal|low|medium|high|xhigh|max|off",
    ),
    ("/login", "Sign in without leaving the chat"),
    ("/logout", "Forget the stored key for this profile"),
    (
        "/whoami",
        "Account, masked key and balance (aliases: /auth, /account)",
    ),
    (
        "/clear",
        "Drop the conversation, keeping the system prompt (alias: /reset)",
    ),
    ("/system [prompt]", "Show or set the system prompt"),
    ("/usage", "Session token totals and cost (alias: /stats)"),
    ("/save [path]", "Write the transcript to .md or .json"),
    ("/copy", "Copy the last answer to the clipboard"),
    ("/footer [mode]", "ephemeral | persistent | off"),
    ("/exit", "Leave the chat (aliases: /quit, Ctrl-D)"),
];

/// Canonical name for an alias the user typed.
pub(crate) fn canonical(name: &str) -> &str {
    match name {
        "?" => "help",
        "m" => "model",
        "effort" | "think" => "reasoning",
        "auth" | "account" => "whoami",
        "reset" => "clear",
        "stats" => "usage",
        "quit" | "q" => "exit",
        _ => name,
    }
}

/// Parse a line that starts with `/`. Returns `NotACommand` for anything else
/// (including a bare `/`), which the caller sends to the model.
pub(crate) fn parse(line: &str) -> Result<Command<'_>, Outcome> {
    let trimmed = line.trim();
    let Some(rest) = trimmed.strip_prefix('/') else {
        return Err(Outcome::NotACommand);
    };
    let mut parts = rest.split_whitespace();
    let Some(raw) = parts.next() else {
        return Err(Outcome::NotACommand);
    };
    let name = canonical(&raw.to_ascii_lowercase()).to_string();
    Ok(Command {
        name,
        args: parts.collect(),
    })
}

/// True when `line` is a slash command the REPL knows. Unknown verbs still
/// count: they get an error instead of being sent to the model.
pub(crate) fn is_slash(line: &str) -> bool {
    line.trim().starts_with('/')
}

fn help_text(topic: Option<&str>) -> String {
    if let Some(topic) = topic {
        let lower = topic.trim_start_matches('/').to_ascii_lowercase();
        let name = canonical(&lower);
        if let Some((usage, blurb)) = HELP_LINES.iter().find(|(u, _)| {
            u.trim_start_matches('/')
                .split_whitespace()
                .next()
                .is_some_and(|n| canonical(n) == name)
        }) {
            return format!("{usage}\n  {blurb}");
        }
        return format!("No help for \"/{name}\". Try /help.");
    }
    let mut out = String::from("Commands:\n");
    for (usage, blurb) in HELP_LINES {
        out.push_str(&format!("  {usage:<20} {blurb}\n"));
    }
    out.push_str("\nPlain text (no leading /) is sent to the model.");
    out
}

/// Everything the handlers need that is not on `Session` itself.
pub(crate) struct Env<'a> {
    pub parsed: &'a ParsedArgs,
    pub env: &'a BTreeMap<String, String>,
    pub config_path: std::path::PathBuf,
    pub base: String,
    pub profile: Option<String>,
}

/// Run one slash command. `out` is stderr, keeping stdout for model text.
pub(crate) fn run(
    session: &mut Session,
    command: &Command<'_>,
    ctx: &Env<'_>,
    out: &mut dyn Write,
) -> Result<Outcome, String> {
    let first = command.args.first().copied();
    match command.name.as_str() {
        "help" => writeln!(out, "{}", help_text(first)).map_err(io_err)?,
        "exit" => return Ok(Outcome::Exit),
        "model" => switch_model(session, first, out)?,
        // `/models <id>` is `/model <id>`, as the issue lists both spellings.
        "models" if first.is_some() => switch_model(session, first, out)?,
        "models" => browse_models(session, ctx, out)?,
        "reasoning" => set_reasoning(session, first, out)?,
        "login" => login(session, ctx, out)?,
        "logout" => logout(session, ctx, out)?,
        "whoami" => whoami(session, ctx, out)?,
        "clear" => {
            session.messages.retain(|m| m["role"] == "system");
            writeln!(out, "{}", term::dim("Conversation cleared.")).map_err(io_err)?;
        }
        "system" => set_system(session, &command.args, out)?,
        "usage" => writeln!(out, "{}", session.usage.report()).map_err(io_err)?,
        "save" => save(session, first, out)?,
        "copy" => copy(session, out)?,
        "footer" => set_footer(session, first, out)?,
        other => {
            writeln!(
                out,
                "{} Unknown command /{other}. Try /help.",
                term::err("error:")
            )
            .map_err(io_err)?;
        }
    }
    Ok(Outcome::Continue)
}

fn io_err(e: std::io::Error) -> String {
    format!("Could not write to the terminal: {e}")
}

fn switch_model(
    session: &mut Session,
    arg: Option<&str>,
    out: &mut dyn Write,
) -> Result<(), String> {
    match arg {
        None => {
            writeln!(out, "Model: {}", term::model_id(&session.model)).map_err(io_err)?;
            if let Some(provider) = provider_of(&session.model) {
                writeln!(out, "{}", term::dim(&format!("Provider: {provider}"))).map_err(io_err)?;
            }
            if let Some(preset) = session.model.strip_prefix("@preset/") {
                writeln!(out, "{}", term::dim(&format!("Preset: {preset}"))).map_err(io_err)?;
            }
        }
        Some(id) => {
            let id = catalog_model_id(id);
            if id.is_empty() {
                return Err("Model id is empty.".into());
            }
            // The conversation stays; only the `model` of the next request
            // changes, and only for this session. `anyr models use` is what
            // changes the saved default.
            session.model = id;
            writeln!(out, "Switched model to {}", term::model_id(&session.model))
                .map_err(io_err)?;
        }
    }
    Ok(())
}

/// `openai` for `openai/gpt-5`; none for a bare id, a preset or `anyrouter/auto`.
fn provider_of(model: &str) -> Option<&str> {
    let (provider, _) = model.split_once('/')?;
    (!provider.is_empty() && !provider.starts_with('@') && provider != "anyrouter")
        .then_some(provider)
}

/// `/models`: the catalog picker on a terminal (a pick switches the model),
/// the plain table where `--dump-tui` or the environment asks for text.
fn browse_models(session: &mut Session, ctx: &Env<'_>, out: &mut dyn Write) -> Result<(), String> {
    use crate::cmd::models::{
        apple_model_available, models_for_picker, pick_model_with, render_model_picker_dump,
    };
    let catalog = models_for_picker(
        ctx.config_path.parent(),
        &ctx.base,
        session.key.as_deref(),
        ctx.env,
    );
    let local = apple_model_available();
    if crate::cmd::dispatch::tui_wants_dump(ctx.parsed, ctx.env) || !term::is_interactive() {
        let table = render_model_picker_dump(&catalog, Some(&session.model), ctx.env, local);
        write!(out, "{table}").map_err(io_err)?;
        return Ok(());
    }
    match pick_model_with(&catalog, Some(&session.model), "Model", local) {
        Ok(id) => switch_model(session, Some(&id), out),
        // Esc leaves the model as it was.
        Err(e) => writeln!(out, "{}", term::dim(&e)).map_err(io_err),
    }
}

fn set_reasoning(
    session: &mut Session,
    arg: Option<&str>,
    out: &mut dyn Write,
) -> Result<(), String> {
    let Some(arg) = arg else {
        let current = session.reasoning_effort.as_deref().unwrap_or("off");
        writeln!(out, "Reasoning effort: {}", term::accent(current)).map_err(io_err)?;
        writeln!(
            out,
            "{}",
            term::dim(&format!("Levels: {} | off", REASONING_LEVELS.join(" | ")))
        )
        .map_err(io_err)?;
        return Ok(());
    };
    let value = arg.trim().to_ascii_lowercase();
    if matches!(value.as_str(), "off" | "none" | "disabled") {
        session.reasoning_effort = None;
        writeln!(out, "Reasoning effort disabled.").map_err(io_err)?;
        return Ok(());
    }
    if !REASONING_LEVELS.contains(&value.as_str()) {
        return Err(format!(
            "Invalid reasoning effort \"{arg}\". Expected one of: {}, or off.",
            REASONING_LEVELS.join(", ")
        ));
    }
    session.reasoning_effort = Some(value.clone());
    writeln!(
        out,
        "Reasoning effort set to {} (applies to supported reasoning models)",
        term::accent(&value)
    )
    .map_err(io_err)?;
    Ok(())
}

fn login(session: &mut Session, ctx: &Env<'_>, out: &mut dyn Write) -> Result<(), String> {
    // `run_login` prints to stdout; that is fine here — a slash command's own
    // output is expected in the session transcript.
    let mut flags = ctx.parsed.flags.clone();
    if let Some(profile) = &ctx.profile {
        flags.insert(
            "profile".into(),
            crate::parse::FlagValue::Value(profile.clone()),
        );
    }
    let next = ParsedArgs {
        command: "login".into(),
        flags,
        passthrough: Vec::new(),
        raw_from: None,
    };
    crate::cmd::login::run_login(&next, ctx.env)?;
    reload_key(session, ctx);
    if let Some(key) = &session.key {
        writeln!(
            out,
            "{} {}",
            term::ok("Ready to chat."),
            term::dim(&mask_api_key(Some(key)))
        )
        .map_err(io_err)?;
    }
    Ok(())
}

fn logout(session: &mut Session, ctx: &Env<'_>, out: &mut dyn Write) -> Result<(), String> {
    // Clear the stored key here rather than through `run_logout`: that command
    // prints to stdout, which in a chat session is the model's output stream.
    // A key supplied by `--key` or the environment cannot be cleared, so it is
    // only mentioned.
    let cleared = clear_stored_key(ctx)?;
    session.key = None;
    reload_key(session, ctx);
    if session.key.is_some() {
        writeln!(
            out,
            "{}",
            term::warn(
                "The key comes from --key or ANYROUTER_API_KEY; unset it to sign out fully."
            )
        )
        .map_err(io_err)?;
    } else if !cleared {
        writeln!(
            out,
            "{}",
            term::dim("No stored credential was found to clear.")
        )
        .map_err(io_err)?;
    }
    writeln!(
        out,
        "Signed out of this chat. Type /login to sign in again."
    )
    .map_err(io_err)?;
    Ok(())
}

/// Drop the active profile's keys from the config file. Returns whether there
/// was anything to clear.
fn clear_stored_key(ctx: &Env<'_>) -> Result<bool, String> {
    let Some(mut cfg) = load_config_if_present(&ctx.config_path) else {
        return Ok(false);
    };
    let Some(profile) = cfg.profiles.get_mut(&cfg.active_profile) else {
        return Ok(false);
    };
    let had = profile.api_key.is_some() || profile.management_key.is_some();
    profile.api_key = None;
    profile.management_key = None;
    if had {
        write_config(&cfg, &ctx.config_path)?;
    }
    Ok(had)
}

fn reload_key(session: &mut Session, ctx: &Env<'_>) {
    let Some(cfg) = load_config_if_present(&ctx.config_path) else {
        return;
    };
    let profile = cfg.profiles.get(&cfg.active_profile);
    if let Some(key) = crate::key::resolve_api_key(&ctx.parsed.flags, ctx.env, profile) {
        session.key = Some(key);
    }
}

fn whoami(session: &Session, ctx: &Env<'_>, out: &mut dyn Write) -> Result<(), String> {
    let Some(key) = &session.key else {
        writeln!(out, "Not signed in. Type /login.").map_err(io_err)?;
        return Ok(());
    };
    writeln!(
        out,
        "Account   {}",
        ctx.profile.as_deref().unwrap_or("default")
    )
    .map_err(io_err)?;
    writeln!(out, "Key       {}", mask_api_key(Some(key))).map_err(io_err)?;
    writeln!(out, "Base URL  {}", ctx.base).map_err(io_err)?;
    match crate::http::fetch_me(&ctx.base, key) {
        Ok(me) => {
            if let Some(label) = me.plan {
                writeln!(out, "Plan      {label}").map_err(io_err)?;
            }
            if let Some(balance) = me.balance {
                writeln!(out, "Balance   {}", crate::http::format_usd(balance)).map_err(io_err)?;
            }
        }
        Err(e) => {
            writeln!(
                out,
                "{}",
                term::dim(&format!(
                    "Balance unavailable: {}",
                    crate::exit::classify(&e).1
                ))
            )
            .map_err(io_err)?;
        }
    }
    Ok(())
}

fn set_system(session: &mut Session, args: &[&str], out: &mut dyn Write) -> Result<(), String> {
    if args.is_empty() {
        match &session.system {
            Some(system) => writeln!(out, "{system}").map_err(io_err)?,
            None => writeln!(out, "{}", term::dim("No system prompt set.")).map_err(io_err)?,
        }
        return Ok(());
    }
    let joined = args.join(" ");
    let prompt = joined.trim();
    if matches!(prompt, "clear" | "off" | "none") {
        session.system = None;
        session.messages.retain(|m| m["role"] != "system");
        writeln!(out, "System prompt cleared.").map_err(io_err)?;
        return Ok(());
    }
    session.system = Some(prompt.to_string());
    session.messages.retain(|m| m["role"] != "system");
    session
        .messages
        .insert(0, json!({"role": "system", "content": prompt}));
    writeln!(out, "System prompt set.").map_err(io_err)?;
    Ok(())
}

fn save(session: &Session, path: Option<&str>, out: &mut dyn Write) -> Result<(), String> {
    let default = default_save_name(crate::civil::now_secs());
    let path = path.unwrap_or(&default);
    let as_json = path.ends_with(".json");
    let body = if as_json {
        serde_json::to_string_pretty(&json!({
            "model": session.model,
            "messages": session.messages,
            "usage": {
                "turns": session.usage.turns,
                "prompt_tokens": session.usage.prompt_tokens,
                "completion_tokens": session.usage.completion_tokens,
                "reasoning_tokens": session.usage.reasoning_tokens,
                "cost": session.usage.cost,
            },
        }))
        .map_err(|e| format!("Could not encode the transcript: {e}"))?
    } else {
        transcript_markdown(session)
    };
    std::fs::write(path, body).map_err(|e| format!("Could not write {path}: {e}"))?;
    writeln!(out, "Saved to {}", term::accent(path)).map_err(io_err)?;
    Ok(())
}

/// `chat-2026-12-02-134501.md` (UTC), so two saves in a day never collide.
fn default_save_name(now: i64) -> String {
    let secs = now.rem_euclid(86_400);
    format!(
        "chat-{}-{:02}{:02}{:02}.md",
        crate::civil::ymd(now),
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// The transcript as Markdown: a heading per turn, system prompt first.
pub(crate) fn transcript_markdown(session: &Session) -> String {
    let mut out = format!("# Chat transcript\n\nModel: `{}`\n", session.model);
    for message in &session.messages {
        let role = message["role"].as_str().unwrap_or("unknown");
        let content = message["content"].as_str().unwrap_or_default();
        let title = match role {
            "system" => "System",
            "user" => "You",
            "assistant" => "Assistant",
            other => other,
        };
        out.push_str(&format!("\n## {title}\n\n{content}\n"));
    }
    out
}

fn copy(session: &Session, out: &mut dyn Write) -> Result<(), String> {
    let Some(reply) = &session.last_reply else {
        return Err("No assistant reply to copy yet.".into());
    };
    crate::onboard::copy_to_clipboard(reply)?;
    writeln!(out, "{}", term::dim("Copied the last answer.")).map_err(io_err)?;
    Ok(())
}

fn set_footer(session: &mut Session, arg: Option<&str>, out: &mut dyn Write) -> Result<(), String> {
    match arg {
        None => {
            writeln!(out, "Footer: {}", term::accent(session.footer.label())).map_err(io_err)?;
            writeln!(out, "{}", term::dim("Modes: ephemeral | persistent | off"))
                .map_err(io_err)?;
            Ok(())
        }
        Some(mode) => {
            session.footer = FooterMode::parse(mode)?;
            writeln!(
                out,
                "Footer set to {}.",
                term::accent(session.footer.label())
            )
            .map_err(io_err)?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_reads_names_aliases_and_arguments() {
        let c = parse("/model deepseek/deepseek-r1").unwrap();
        assert_eq!(c.name, "model");
        assert_eq!(c.args, vec!["deepseek/deepseek-r1"]);

        assert_eq!(parse("/m").unwrap().name, "model");
        assert_eq!(parse("/MODELS").unwrap().name, "models");
        assert_eq!(parse("/?").unwrap().name, "help");
        assert_eq!(parse("/effort high").unwrap().name, "reasoning");
        assert_eq!(parse("/think").unwrap().name, "reasoning");
        assert_eq!(parse("/quit").unwrap().name, "exit");
        assert_eq!(parse("/reset").unwrap().name, "clear");
        assert_eq!(parse("/stats").unwrap().name, "usage");
        assert_eq!(parse("/auth").unwrap().name, "whoami");

        // Extra words are kept for /system, /save.
        let sys = parse("/system be terse and kind").unwrap();
        assert_eq!(sys.args, vec!["be", "terse", "and", "kind"]);
    }

    #[test]
    fn plain_text_and_a_bare_slash_are_not_commands() {
        assert_eq!(parse("hello"), Err(Outcome::NotACommand));
        assert_eq!(parse("/"), Err(Outcome::NotACommand));
        assert_eq!(
            parse("  /help"),
            Ok(Command {
                name: "help".into(),
                args: vec![]
            })
        );
    }

    #[test]
    fn is_slash_marks_anything_that_starts_with_a_slash() {
        assert!(is_slash("/help"));
        assert!(is_slash("  /model"));
        assert!(!is_slash("help"));
    }

    #[test]
    fn help_lists_every_command_and_answers_a_topic() {
        let all = help_text(None);
        for name in [
            "help",
            "model",
            "reasoning",
            "login",
            "logout",
            "whoami",
            "clear",
            "system",
            "usage",
            "save",
            "copy",
            "footer",
            "exit",
        ] {
            assert!(
                all.contains(&format!("/{name}")),
                "{name} missing from help"
            );
        }
        let detail = help_text(Some("m"));
        assert!(detail.starts_with("/model [id]"), "{detail}");
        assert!(help_text(Some("nonsense")).contains("No help"));
    }

    #[test]
    fn reasoning_accepts_the_documented_levels_and_off() {
        let mut session = Session::for_test();
        let mut out = Vec::new();
        for level in REASONING_LEVELS {
            set_reasoning(&mut session, Some(level), &mut out).unwrap();
            assert_eq!(session.reasoning_effort.as_deref(), Some(*level));
        }
        set_reasoning(&mut session, Some("off"), &mut out).unwrap();
        assert_eq!(session.reasoning_effort, None);
        let err = set_reasoning(&mut session, Some("turbo"), &mut out).unwrap_err();
        assert!(err.contains("Invalid reasoning effort"), "{err}");
    }

    #[test]
    fn footer_modes_switch_and_reject_typos() {
        let mut session = Session::for_test();
        let mut out = Vec::new();
        set_footer(&mut session, Some("persistent"), &mut out).unwrap();
        assert_eq!(session.footer, FooterMode::Persistent);
        set_footer(&mut session, Some("off"), &mut out).unwrap();
        assert_eq!(session.footer, FooterMode::Off);
        assert!(set_footer(&mut session, Some("sometimes"), &mut out).is_err());
    }

    #[test]
    fn system_prompt_replaces_the_leading_message() {
        let mut session = Session::for_test();
        let mut out = Vec::new();
        session
            .messages
            .push(json!({"role": "user", "content": "hi"}));
        set_system(&mut session, &["be", "brief"], &mut out).unwrap();
        assert_eq!(session.messages[0]["role"], "system");
        assert_eq!(session.messages[0]["content"], "be brief");
        set_system(&mut session, &["clear"], &mut out).unwrap();
        assert_eq!(session.system, None);
        assert_eq!(session.messages[0]["role"], "user");
    }

    #[test]
    fn clear_keeps_the_system_prompt() {
        let mut session = Session::for_test();
        session.system = Some("rules".into());
        session
            .messages
            .push(json!({"role": "system", "content": "rules"}));
        session
            .messages
            .push(json!({"role": "user", "content": "hi"}));
        session
            .messages
            .push(json!({"role": "assistant", "content": "hello"}));
        let ctx = Env {
            parsed: &ParsedArgs::default(),
            env: &BTreeMap::new(),
            config_path: std::path::PathBuf::from("/nonexistent/config.yaml"),
            base: "https://example.test/api".into(),
            profile: None,
        };
        let mut out = Vec::new();
        let cmd = Command {
            name: "clear".into(),
            args: vec![],
        };
        assert_eq!(
            run(&mut session, &cmd, &ctx, &mut out).unwrap(),
            Outcome::Continue
        );
        assert_eq!(session.messages.len(), 1);
        assert_eq!(session.messages[0]["role"], "system");
    }

    #[test]
    fn clear_keeps_the_session_totals_because_the_money_was_spent() {
        let mut session = Session::for_test();
        session.usage.turns = 2;
        session.usage.cost = 0.5;
        let ctx = Env {
            parsed: &ParsedArgs::default(),
            env: &BTreeMap::new(),
            config_path: std::path::PathBuf::from("/nonexistent/config.yaml"),
            base: "https://example.test/api".into(),
            profile: None,
        };
        let cmd = Command {
            name: "clear".into(),
            args: vec![],
        };
        run(&mut session, &cmd, &ctx, &mut Vec::new()).unwrap();
        assert_eq!((session.usage.turns, session.usage.cost), (2, 0.5));
    }

    #[test]
    fn model_names_its_provider_and_a_switch_keeps_the_history() {
        let mut session = Session::for_test();
        session
            .messages
            .push(json!({"role": "user", "content": "hi"}));
        let mut out = Vec::new();
        switch_model(&mut session, Some("deepseek/deepseek-r1"), &mut out).unwrap();
        assert_eq!(session.model, "deepseek/deepseek-r1");
        assert_eq!(session.messages.len(), 1);
        out.clear();
        switch_model(&mut session, None, &mut out).unwrap();
        let shown = String::from_utf8(out).unwrap();
        assert!(shown.contains("deepseek/deepseek-r1") && shown.contains("Provider: deepseek"));
        assert_eq!(
            provider_of("anyrouter/auto"),
            None,
            "a preset is not a provider"
        );
        assert_eq!(provider_of("@preset/fast"), None);
        assert_eq!(provider_of("gpt-5"), None);
    }

    #[test]
    fn the_default_save_name_carries_the_time_so_saves_do_not_collide() {
        let at = 1_800_000_000 + 3_661; // 09:01:01 UTC
        assert_eq!(
            default_save_name(at),
            format!("chat-{}-090101.md", crate::civil::ymd(at))
        );
        assert_ne!(default_save_name(at), default_save_name(at + 1));
    }

    #[test]
    fn transcript_markdown_labels_each_role() {
        let mut session = Session::for_test();
        session
            .messages
            .push(json!({"role": "system", "content": "rules"}));
        session
            .messages
            .push(json!({"role": "user", "content": "hi"}));
        session
            .messages
            .push(json!({"role": "assistant", "content": "hello"}));
        let md = transcript_markdown(&session);
        for want in [
            "## System",
            "rules",
            "## You",
            "hi",
            "## Assistant",
            "hello",
        ] {
            assert!(md.contains(want), "{want} missing in {md}");
        }
    }

    #[test]
    fn save_writes_markdown_or_json_by_extension() {
        let mut session = Session::for_test();
        session
            .messages
            .push(json!({"role": "user", "content": "hi"}));
        let dir = std::env::temp_dir().join(format!("anyr-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut out = Vec::new();
        let md = dir.join("chat.md");
        save(&session, Some(md.to_str().unwrap()), &mut out).unwrap();
        assert!(std::fs::read_to_string(&md).unwrap().contains("## You"));
        let js = dir.join("chat.json");
        save(&session, Some(js.to_str().unwrap()), &mut out).unwrap();
        let parsed: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&js).unwrap()).unwrap();
        assert_eq!(parsed["messages"][0]["content"], "hi");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
