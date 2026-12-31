//! Agents that another app starts: T3 Code through a wrapper file, an editor
//! through `anyr acp`. The app owns the session, so the agent gets the
//! account, the endpoint and the model, and nothing else: no saved config
//! write, no model check, no prompt, no MCP or team setup, no output.

use std::collections::BTreeMap;
use std::path::Path;

use crate::cmd::decision::{chat_model_error, is_systemone_model};
use crate::cmd::dispatch::config_path;
use crate::cmd::launch::{resolve_session_model, CacheSpot};
use crate::cmd::models::APPLE_MODEL_ID;
use crate::config::load_config;
use crate::install::{ensure_tool_installed, find_on_path, Install};
use crate::key::{
    no_key_error, profile_for_agent, resolve_base_url, resolve_launch_key, resolve_launch_model,
};
use crate::parse::ParsedArgs;
use crate::spawn::{
    apply_model_id_routing, apply_routing_env, build_tool_env, default_profile_for_env,
    env_command_path, is_auto_model, model_args_for, provider_args_for, resolve_tool,
    BuildToolEnvInput,
};

/// The hidden command the wrapper files run.
pub const COMMAND: &str = "__agent";

pub(crate) struct Session {
    pub(crate) env: BTreeMap<String, String>,
    /// Provider and model switches the agent takes before its own arguments.
    pub(crate) args: Vec<String>,
    pub(crate) model: String,
    pub(crate) context_window: Option<i64>,
    /// The agent's command from the config: a name or a path.
    pub(crate) command: String,
    /// The gateway [`resolve_base_url`] chose. The machine sandbox allowlists
    /// this value, never a base URL from the agent's environment or the folder.
    pub(crate) base_url: String,
}

/// What `tool_name` needs to run on AnyRouter. Reads the config and never
/// writes it: an app starts several of these at once.
pub(crate) fn session(
    tool_name: &str,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<Session, String> {
    let path = config_path(parsed, env);
    let config = load_config(&path)?;
    let (key, _) = resolve_launch_key(&parsed.flags, env, config.as_ref(), tool_name)
        .ok_or_else(no_key_error)?;
    let stored = config
        .as_ref()
        .and_then(|c| profile_for_agent(c, &parsed.flags, env, tool_name));
    let base = resolve_base_url(&parsed.flags, stored)?;
    let mut profile = stored
        .cloned()
        .unwrap_or_else(|| default_profile_for_env(Some(&base), Some(&key)));
    profile.base_url = Some(base.clone());
    let tool = resolve_tool(config.as_ref(), tool_name)?;
    let mut routing = config
        .as_ref()
        .and_then(|c| c.agent_binding(tool_name))
        .map(|b| b.routing.clone())
        .unwrap_or_default();
    let requested = resolve_launch_model(&parsed.flags, config.as_ref(), &profile, tool_name);
    if is_systemone_model(&requested) {
        return Err(chat_model_error(&requested, tool_name));
    }
    if requested == APPLE_MODEL_ID {
        return Err(crate::exit::tag(
            crate::exit::USAGE,
            format!("{APPLE_MODEL_ID} runs only in anyr chat; pass --model anyrouter/auto"),
        ));
    }
    let requested = apply_model_id_routing(&requested, &mut routing);
    let spot = CacheSpot {
        dir: path.parent(),
        dry_run: parsed.flag_true("dry-run"),
    };
    let (model, context_window) =
        resolve_session_model(&requested, &base, Some(&key), env, &spot, false).into_parts();
    let mut agent_env = build_tool_env(BuildToolEnvInput {
        tool_name,
        tool: &tool,
        profile: &profile,
        api_key: &key,
        model: &model,
        effort: None,
        context_window,
        min_context: routing.min_context,
        model_map: None,
    });
    apply_routing_env(&mut agent_env, &routing, tool_name);
    agent_env.insert(crate::autoupdate::ENV_LAUNCHER_CHILD.into(), "1".into());
    let mode = if is_auto_model(&model) {
        "auto"
    } else {
        "concrete"
    };
    let mut args = provider_args_for(tool_name, &profile);
    args.extend(model_args_for(tool_name, &model, mode, context_window));
    Ok(Session {
        env: agent_env,
        args,
        model,
        context_window,
        command: tool.command,
        base_url: base,
    })
}

/// Become `command`: the app's signals and pipes then reach the agent itself.
/// Windows has no exec, so there it runs as a child.
pub(crate) fn exec(command: &str, args: &[String], extra: &BTreeMap<String, String>) -> i32 {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = std::process::Command::new(command)
            .args(args)
            .envs(extra)
            .env_remove(crate::launcher::SCREEN_ENV)
            .exec();
        eprintln!("Could not start \"{command}\": {err}");
        1
    }
    #[cfg(not(unix))]
    crate::spawn::spawn_child(command, args, extra, &[])
}

/// `__agent <tool> [--config p] [--profile n] [--model m] -- <args>`.
pub(crate) fn run(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<i32, String> {
    let tool = parsed.command.as_str();
    let args = &parsed.passthrough;
    // A version check needs no account, and apps run it often.
    if args.len() == 1 && args[0] == "--version" {
        let config = load_config(&config_path(parsed, env))?;
        let command = resolve_tool(config.as_ref(), tool)?.command;
        let command = agent_path(tool, &command, env)?;
        return Ok(exec(&command, args, &BTreeMap::new()));
    }
    let session = session(tool, parsed, env)?;
    let command = agent_path(tool, &session.command, env)?;
    Ok(exec(
        &command,
        &[&session.args[..], args].concat(),
        &session.env,
    ))
}

/// The installed agent, or the exit-7 error with its install command.
pub(crate) fn agent_path(
    tool: &str,
    command: &str,
    env: &BTreeMap<String, String>,
) -> Result<String, String> {
    let command = env_command_path(tool, env).unwrap_or_else(|| command.to_string());
    ensure_tool_installed(tool, &command, Install::Never)
}

/// The wrapper file for `tool`: one path an app can use as the agent's binary.
///
/// `dirs` go last on PATH, so an app started without the shell's PATH still
/// finds the agent, and a newer agent on PATH still wins.
pub(crate) fn wrapper(tool: &str, anyr: &str, dirs: &[String], flags: &[(&str, String)]) -> String {
    let mut line = format!("exec {} {COMMAND} {tool}", quote(anyr));
    for (name, value) in flags {
        line.push_str(&format!(" --{name} {}", quote(value)));
    }
    let dirs: String = dirs.iter().map(|d| format!(":{}", quote(d))).collect();
    format!(
        "#!/bin/sh\n# Written by `anyr t3`: runs {tool} on your AnyRouter account.\nPATH=\"$PATH\"{dirs}\nexport PATH\n{line} -- \"$@\"\n"
    )
}

/// The value `wrapper` wrote for `--name`. Account names and model ids hold no
/// quotes, so the value ends at the next one.
pub(crate) fn wrapper_flag(text: &str, name: &str) -> Option<String> {
    let (_, rest) = text.split_once(&format!(" --{name} '"))?;
    Some(rest.split_once('\'')?.0.to_string())
}

fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// This binary as the user reaches it. The name on PATH survives an upgrade
/// that moves the real file, so it wins when it is the same program.
pub(crate) fn own_path() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("Could not find anyr itself: {e}"))?;
    let real = std::fs::canonicalize(&exe).ok();
    let on_path = ["anyr", "anyrouter", "ar"]
        .iter()
        .filter_map(|name| find_on_path(name))
        .find(|p| Path::new(p).is_absolute() && std::fs::canonicalize(p).ok() == real);
    Ok(on_path.unwrap_or_else(|| exe.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapper_quotes_paths_and_keeps_the_apps_arguments_after_the_separator() {
        let text = wrapper(
            "claude",
            "/opt/my tools/anyr",
            &["/home/o'neil/bin".into()],
            &[("config", "/c.yaml".into())],
        );
        assert!(text.starts_with("#!/bin/sh\n"), "{text}");
        assert!(
            text.contains("PATH=\"$PATH\":'/home/o'\\''neil/bin'\n"),
            "{text}"
        );
        assert!(
            text.ends_with(
                "exec '/opt/my tools/anyr' __agent claude --config '/c.yaml' -- \"$@\"\n"
            ),
            "{text}"
        );
    }
}
