use std::collections::BTreeMap;

use crate::auth::acquire_api_key;
use crate::cmd::settings::{self, Setting};
use crate::config::{load_config, write_config, DEFAULT_PROFILE};
use crate::install::{ensure_tool_installed, Install};
use crate::key::{
    mask_api_key, mask_secrets, profile_for_agent, resolve_base_url, resolve_launch_key,
    resolve_launch_model, KeySource,
};
use crate::parse::{get_string_flag, ParsedArgs};
use crate::spawn::{
    apply_model_id_routing, apply_routing_env, build_tool_env, catalog_context_window,
    catalog_model_id, crush_user_dir, default_profile_for_env, display_model_id, env_command_path,
    fx_connection, fx_settings_path, grok_user_home, is_auto_model, is_user_preset,
    is_virtual_preset, model_args_for, model_id_for_tool, normalize_effort,
    opencode_standalone_args, prepare_crush_config, prepare_grok_home, prepare_pi_wrapper,
    provider_args_for, render_dry_run, resolve_tool, spawn_child, tool_base_url, BuildToolEnvInput,
    GROK_UNSET_ENV,
};
use crate::spawn::{check_fx_version, fx_version, prepare_fx_settings};
use crate::team::{self, skills};
use crate::term;

use crate::cmd::decision::{chat_model_error, is_systemone_model};
use crate::cmd::dispatch::{catalog_lookup_enabled, config_path};
use crate::cmd::login::persist_login;
use crate::cmd::models::{apply_claude_alias_flags, APPLE_MODEL_ID};

pub(crate) struct ResolvedModel {
    id: String,
    context_window: Option<i64>,
    /// The catalog read to resolve `id`, kept so pi does not read it again.
    catalog: Option<Vec<crate::http::CatalogModel>>,
    refresh: crate::launch_cache::Refresh,
    /// The model's window was asked for and nobody answered in time.
    lookup_failed: bool,
}

impl ResolvedModel {
    /// The model id and its context window.
    #[cfg(feature = "native")]
    pub(crate) fn into_parts(self) -> (String, Option<i64>) {
        (self.id, self.context_window)
    }
}

/// Where the launch caches live: next to the config file.
pub(crate) struct CacheSpot<'a> {
    pub(crate) dir: Option<&'a std::path::Path>,
    pub(crate) dry_run: bool,
}

/// The catalog the model resolution already read, or the cached one, so an
/// agent that writes its own model list (pi, crush) never fetches it twice.
///
/// With no cached copy it waits longer than a normal launch and says so on
/// stderr unless `quiet`. None means the catalog could not be loaded, so the
/// caller must not write a list as if it were complete.
fn take_catalog(
    resolved: &mut ResolvedModel,
    spot: &CacheSpot<'_>,
    base: &str,
    key: &str,
    quiet: bool,
) -> Option<Vec<crate::http::CatalogModel>> {
    let models = match resolved.catalog.take() {
        Some(models) => Some(models),
        None => {
            let launch = crate::launch_cache::catalog_for_list(
                spot.dir,
                base,
                Some(key),
                spot.dry_run,
                &|| {
                    if !quiet {
                        eprintln!("{} loading the model list", term::dim("anyr:"));
                    }
                },
            );
            resolved.refresh = resolved.refresh.take().or(launch.refresh);
            launch.models
        }
    };
    models.filter(|m| !m.is_empty())
}

/// The agents a launch hands the whole model list.
fn lists_models(agent: &str) -> bool {
    matches!(agent, "pi" | "crush" | "fx" | "opencode" | "kilo")
}

/// The agent writes the catalog into its own config, and the model lookup will
/// not ask for it. Pi still wants the list when catalog lookup is off.
fn prefetch_catalog(
    tool: &str,
    model: &str,
    env: &BTreeMap<String, String>,
    spot: &CacheSpot<'_>,
    base: &str,
    key: &str,
) -> bool {
    // No threads there: the list stays where `catalog_or_selected` fetches it.
    if !cfg!(feature = "native") || spot.dry_run {
        return false;
    }
    let wants = tool == "pi" || (lists_models(tool) && catalog_lookup_enabled(env));
    if !wants || crate::launch_cache::catalog_is_cached(spot.dir, base, Some(key)) {
        return false;
    }
    // A concrete model already fetches the catalog beside the other lookups,
    // unless a saved window let that lookup return before opening the list.
    if !is_virtual_preset(model) && !is_user_preset(model) && catalog_lookup_enabled(env) {
        let now = crate::launch_cache::now_secs();
        if crate::launch_cache::cached_window(spot.dir, base, Some(key), model, now).is_none() {
            return false;
        }
    }
    true
}

/// `take_catalog` for an agent that rebuilds its list on every launch: a
/// failed load leaves only the selected model, and the launch says so.
fn catalog_or_selected(
    resolved: &mut ResolvedModel,
    spot: &CacheSpot<'_>,
    base: &str,
    key: &str,
    quiet: bool,
    agent: &str,
) -> Vec<crate::http::CatalogModel> {
    take_catalog(resolved, spot, base, key, quiet).unwrap_or_else(|| {
        if !quiet && !spot.dry_run {
            eprintln!(
                "{} the model list is unavailable; {agent} lists only the selected model.",
                term::dim("anyr:")
            );
        }
        Vec::new()
    })
}

/// Run `a` and `b` at the same time where threads exist.
#[cfg(feature = "native")]
pub(crate) fn both<A: Send, B: Send>(
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
) -> (A, B) {
    std::thread::scope(|s| {
        let b = s.spawn(b);
        let a = a();
        (a, b.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
    })
}

#[cfg(not(feature = "native"))]
pub(crate) fn both<A, B>(a: impl FnOnce() -> A, b: impl FnOnce() -> B) -> (A, B) {
    (a(), b())
}

/// `both`, but in turn on this thread when `a` has nothing to wait for: a
/// thread costs more than the work it would take.
fn both_if<A: Send, B: Send>(
    wait: bool,
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
) -> (A, B) {
    if wait {
        both(a, b)
    } else {
        (a(), b())
    }
}

pub(crate) fn resolve_session_model(
    requested: &str,
    base: &str,
    key: Option<&str>,
    env: &BTreeMap<String, String>,
    spot: &CacheSpot<'_>,
    needs_list: bool,
) -> ResolvedModel {
    let requested = catalog_model_id(requested);
    let id = if is_auto_model(&requested) {
        display_model_id(&requested)
    } else {
        requested
    };
    if is_virtual_preset(&id) || is_user_preset(&id) || !catalog_lookup_enabled(env) {
        // Virtual anyrouter/* stays the preset + floor suffix. Do not remap
        // onto a catalog SKU or inherit auto's 200k listing window.
        return ResolvedModel {
            id,
            context_window: None,
            catalog: None,
            refresh: None,
            lookup_failed: false,
        };
    }
    let now = crate::launch_cache::now_secs();
    // A window saved by an earlier launch needs no network at all.
    if let Some(window) = crate::launch_cache::cached_window(spot.dir, base, key, &id, now) {
        return ResolvedModel {
            id,
            context_window: Some(window),
            catalog: None,
            refresh: None,
            lookup_failed: false,
        };
    }
    // A catalog copy on disk (fresh or stale) is read as before, and an agent
    // that writes the whole list into its own config needs the catalog anyway.
    if spot.dry_run || needs_list || crate::launch_cache::catalog_is_cached(spot.dir, base, key) {
        #[allow(unused_mut)]
        let mut resolved = resolve_from_catalog(id, base, key, spot);
        // The copy has no such row (an alias, or a model newer than the copy):
        // ask for this one model.
        #[cfg(feature = "native")]
        if resolved.context_window.is_none() && !spot.dry_run {
            if let Ok(crate::http::ModelWindow::Known(window)) =
                crate::http::fetch_model_window(base, key, &resolved.id, MODEL_WINDOW_FETCH)
            {
                crate::launch_cache::save_window(spot.dir, base, key, &resolved.id, window, now);
                resolved.context_window = Some(window);
            }
        }
        return resolved;
    }
    // Cold: ask for this one model first, a few KB instead of the 3 MB list.
    #[cfg(feature = "native")]
    {
        use crate::http::ModelWindow;
        match crate::http::fetch_model_window(base, key, &id, MODEL_WINDOW_FETCH) {
            Ok(ModelWindow::Known(window)) => {
                crate::launch_cache::save_window(spot.dir, base, key, &id, window, now);
                return ResolvedModel {
                    id,
                    context_window: Some(window),
                    catalog: None,
                    refresh: None,
                    lookup_failed: false,
                };
            }
            Ok(ModelWindow::Unlisted) => {
                return ResolvedModel {
                    id,
                    context_window: None,
                    catalog: None,
                    refresh: None,
                    lookup_failed: false,
                };
            }
            // An alias or an unknown id: only the list can resolve it.
            Ok(ModelWindow::NotFound) => {}
            // No answer: no window, and never a guessed one.
            Err(_) => {
                return ResolvedModel {
                    id,
                    context_window: None,
                    catalog: None,
                    refresh: None,
                    lookup_failed: true,
                };
            }
        }
    }
    resolve_from_catalog(id, base, key, spot)
}

fn resolve_from_catalog(
    id: String,
    base: &str,
    key: Option<&str>,
    spot: &CacheSpot<'_>,
) -> ResolvedModel {
    let launch = crate::launch_cache::catalog_for_launch(spot.dir, base, key, spot.dry_run);
    ResolvedModel {
        lookup_failed: launch.models.is_none() && !spot.dry_run,
        context_window: launch
            .models
            .as_deref()
            .and_then(|models| catalog_context_window(&id, models)),
        id,
        catalog: launch.models,
        refresh: launch.refresh,
    }
}

/// How long a cold launch waits on one model's window.
#[cfg(feature = "native")]
const MODEL_WINDOW_FETCH: std::time::Duration = std::time::Duration::from_secs(2);

/// An exit this soon after spawn is a launch failure, not a session ending.
const LAUNCH_FAILURE_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

/// Spawn the agent. When it fails right away, name a forwarded flag its
/// `--help` does not list: the usual cause is a flag from another agent.
#[cfg_attr(not(feature = "native"), allow(unused_variables))]
#[allow(clippy::too_many_arguments)]
fn run_agent(
    tool_name: &str,
    resolved: &str,
    args: &[String],
    env: &BTreeMap<String, String>,
    env_map: &BTreeMap<String, String>,
    unset: &[&str],
    forwarded: &[String],
    raw_from: usize,
) -> i32 {
    let started = std::time::Instant::now();
    #[cfg(feature = "native")]
    crate::counters::spawning(tool_name);
    let spawn = || spawn_child(resolved, args, env_map, unset);
    #[cfg(feature = "native")]
    let code = if tool_name == "claude" {
        crate::claude_settings::guard(env, spawn)
    } else {
        spawn()
    };
    #[cfg(not(feature = "native"))]
    let code = spawn();
    let forwarded_flags = forwarded.iter().any(|a| a.starts_with("--"));
    if code != 0 && forwarded_flags && started.elapsed() < LAUNCH_FAILURE_WINDOW {
        let hint = crate::spawn::help_text(resolved).and_then(|help| {
            crate::cmd::portable::unknown_flag_hint(tool_name, &help, forwarded, raw_from)
        });
        if let Some(hint) = hint {
            eprintln!("{} {hint}", term::dim("anyr:"));
        }
    }
    code
}

pub(crate) fn run_launch(
    tool_name: &str,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    launch(tool_name, parsed, env, None)
}

/// `--json` (or `ANYR_OUTPUT=json`) was asked for, so `--dry-run` must print
/// one JSON object instead of the text form. `commands::run` already folds
/// the env var into the parsed `json` flag, but direct callers may not.
fn dry_run_json_requested(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> bool {
    parsed.flag_true("json")
        || env
            .get("ANYR_OUTPUT")
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("json"))
}

/// Env for the JSON plan: every value goes through the text dry-run's
/// `redact_value` (name-based) and then `mask_secrets` (catches a full key
/// embedded in a larger string, e.g. a JSON config value) so nothing leaks.
fn redacted_env(env_map: &BTreeMap<String, String>) -> serde_json::Map<String, serde_json::Value> {
    let mut out = serde_json::Map::new();
    for (k, v) in env_map {
        out.insert(
            k.clone(),
            serde_json::Value::String(mask_secrets(&crate::spawn::redact_value(k, v))),
        );
    }
    out
}

/// What, if anything, keeps a plan from being executed. These are plan-level
/// decisions; the process exit table in `crate::exit` is unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    Ready,
    KeySetup,
    Install,
    Auth,
    Unsupported,
}

impl Need {
    /// The code `settle` reports for this need: 0 launched, 3 no key or a
    /// rejected one, 7 agent not installed, 1 unsupported.
    pub(crate) fn code(self) -> i32 {
        match self {
            Need::Ready => crate::exit::OK,
            Need::KeySetup | Need::Auth => crate::exit::AUTH,
            Need::Install => crate::exit::AGENT_NOT_INSTALLED,
            Need::Unsupported => crate::exit::ERROR,
        }
    }
}

/// A launch, fully resolved and safe to inspect before anything is spawned.
/// `plan()` is pure; `settle()` reads this and decides what still needs doing;
/// the dry-run JSON renders from the same object, so the preview and the real
/// spawn cannot drift apart.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LaunchPlan {
    pub(crate) tool_name: String,
    pub(crate) profile: String,
    pub(crate) command: String,
    pub(crate) args: Vec<String>,
    pub(crate) env: BTreeMap<String, String>,
    pub(crate) model: String,
    pub(crate) base_url: String,
    pub(crate) mcp_decision: crate::mcp_wiring::Decision,
    pub(crate) agent_mode: bool,
    pub(crate) effort: Option<String>,
    pub(crate) context_window: Option<i64>,
    pub(crate) unset: Vec<String>,
    // Facts used for rendering and settling, never printed raw.
    key_masked: String,
    mcp_summary: String,
    fx_preview: Option<String>,
    notice: Option<String>,
    banner: Vec<String>,
    dry_run: bool,
    has_key: bool,
    auth_failed: bool,
}

/// Everything `plan()` needs, already gathered by `launch()`. Every field is
/// an input the planner actually uses; no hidden I/O or prompts happen here.
#[derive(Clone, Copy)]
pub(crate) struct PlanInput<'a> {
    pub(crate) tool_name: &'a str,
    pub(crate) profile: &'a str,
    pub(crate) command: &'a str,
    pub(crate) args: &'a [String],
    pub(crate) env: &'a BTreeMap<String, String>,
    pub(crate) model: &'a str,
    pub(crate) base_url: &'a str,
    pub(crate) key: &'a str,
    pub(crate) effort: Option<&'a str>,
    pub(crate) context_window: Option<i64>,
    pub(crate) unset: &'a [&'a str],
    pub(crate) mcp_decision: &'a crate::mcp_wiring::Decision,
    pub(crate) mcp_summary: &'a str,
    pub(crate) fx_preview: Option<&'a str>,
    pub(crate) notice: Option<&'a str>,
    pub(crate) banner: &'a [String],
    pub(crate) agent_mode: bool,
    pub(crate) dry_run: bool,
    pub(crate) auth_failed: bool,
}

/// Pure gather → plan step. Resolves flags/env/config/profile into one value
/// that can be unit-tested without a TTY, network or config file.
pub(crate) fn plan(input: PlanInput<'_>) -> LaunchPlan {
    LaunchPlan {
        tool_name: input.tool_name.to_string(),
        profile: input.profile.to_string(),
        command: input.command.to_string(),
        args: input.args.to_vec(),
        env: input.env.clone(),
        model: input.model.to_string(),
        base_url: input.base_url.to_string(),
        mcp_decision: input.mcp_decision.clone(),
        agent_mode: input.agent_mode,
        effort: input.effort.map(str::to_string),
        context_window: input.context_window,
        unset: input.unset.iter().map(|s| (*s).to_string()).collect(),
        key_masked: mask_api_key(Some(input.key)),
        mcp_summary: input.mcp_summary.to_string(),
        fx_preview: input.fx_preview.map(str::to_string),
        notice: input.notice.map(str::to_string),
        banner: input.banner.to_vec(),
        dry_run: input.dry_run,
        has_key: !input.key.trim().is_empty(),
        auth_failed: input.auth_failed,
    }
}

/// plan → exit decision. Called once after gather and again (on the settled
/// plan) before spawn; no prompts or installs happen inside.
pub(crate) fn settle(plan: &LaunchPlan) -> Need {
    if plan.auth_failed {
        return Need::Auth;
    }
    if plan.model.is_empty() || plan.base_url.is_empty() {
        return Need::Unsupported;
    }
    if !plan.has_key {
        return Need::KeySetup;
    }
    if plan.command.is_empty() {
        return Need::Install;
    }
    Need::Ready
}

impl LaunchPlan {
    /// The settled plan as one JSON object: command, args, redacted env,
    /// model, base URL, masked key, and the decision fields an agent can act
    /// on. Single line so `jq` gets exactly one document, nothing else.
    pub(crate) fn to_json(&self) -> String {
        let masked_args: Vec<serde_json::Value> = self
            .args
            .iter()
            .map(|a| serde_json::Value::String(mask_secrets(a)))
            .collect();
        let mut obj = serde_json::json!({
            "agent": self.tool_name,
            "command": mask_secrets(&self.command),
            "args": masked_args,
            "env": redacted_env(&self.env),
            "model": mask_secrets(&self.model),
            "base_url": mask_secrets(&self.base_url),
            "key_masked": self.key_masked,
            "effort": self.effort,
            "context_window": self.context_window,
            "unset": self.unset,
            "dry_run": self.dry_run,
            "mcp": mask_secrets(
                self.mcp_summary
                    .strip_prefix("mcp: ")
                    .unwrap_or(&self.mcp_summary),
            ),
            "agent_mode": self.agent_mode,
        });
        if let Some(notice) = &self.notice {
            obj["notice"] = serde_json::Value::String(notice.clone());
        }
        if !self.banner.is_empty() {
            obj["banner"] = serde_json::json!(self.banner);
        }
        if let Some(preview) = &self.fx_preview {
            obj["fx_settings"] = serde_json::Value::String(mask_secrets(preview));
        }
        serde_json::to_string(&obj).unwrap_or_else(|_| "{}".into())
    }
}

/// Headless one-shot run for `anyr delegate`: same gateway env as a normal
/// launch, but the agent gets the task through its non-interactive mode, the
/// saved config is left alone, and `extra_env` is added to the child.
pub(crate) struct Headless {
    pub(crate) args: Vec<String>,
    pub(crate) extra_env: Vec<(String, String)>,
}

#[allow(clippy::too_many_arguments)]
/// The settle gate just before a spawn: a plan that is not `Ready` is a
/// plan-level need (2/3/4/5), reported with the same tagged-error convention
/// as the rest of the CLI. Real gathers always reach `Ready`; this keeps the
/// plan the single source of truth for "can we launch".
fn check_ready(
    tool_name: &str,
    profile: &str,
    command: &str,
    args: &[String],
    env_map: &BTreeMap<String, String>,
    key: &str,
    model: &str,
    base: &str,
    effort: Option<&str>,
    context_window: Option<i64>,
    unset: &[&str],
    mcp_decision: &crate::mcp_wiring::Decision,
    mcp_summary: &str,
    agent_mode: bool,
) -> Result<(), String> {
    let planned = plan(PlanInput {
        tool_name,
        profile,
        command,
        args,
        env: env_map,
        model,
        base_url: base,
        key,
        effort,
        context_window,
        unset,
        mcp_decision,
        mcp_summary,
        fx_preview: None,
        notice: None,
        banner: &[],
        agent_mode,
        dry_run: false,
        auth_failed: false,
    });
    match settle(&planned) {
        Need::Ready => Ok(()),
        need => Err(crate::exit::tag(
            need.code(),
            format!("cannot launch {tool_name}: {need:?}"),
        )),
    }
}

/// Files that live only as long as one launch: merged copies of files the user
/// passed, and the skills plugin. They can hold keys, so the directory is
/// private, and it goes away with this value.
struct RunDir(std::path::PathBuf);

impl Drop for RunDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_run_dir(
    dir: &std::path::Path,
    files: &[(std::path::PathBuf, String)],
    agent: &str,
    plugin: Option<&skills::Plugin>,
) -> Result<Option<RunDir>, String> {
    let plugin = plugin.and_then(|p| p.to_copy(agent));
    if files.is_empty() && plugin.is_none() {
        return Ok(None);
    }
    let guard = RunDir(dir.to_path_buf());
    // A killed run that had this process id may have left its own.
    let _ = std::fs::remove_dir_all(dir);
    crate::config::ensure_private_dir(dir)
        .and_then(|()| {
            for (path, body) in files {
                crate::config::write_private(path, body.as_bytes())?;
            }
            plugin.map_or(Ok(()), |p| p.copy_to(agent, dir))
        })
        .map_err(|e| {
            format!(
                "Could not prepare the launch files in {}: {e}",
                dir.display()
            )
        })?;
    Ok(Some(guard))
}

/// The skills `agent` gets: none with `--no-skills`, and not AnyRouter's own
/// for a Claude Code user who has the AnyRouter plugin, which holds them.
fn session_skills(
    agent: &str,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    cfg: Option<&crate::config::Config>,
    home: Option<&std::path::Path>,
) -> Option<skills::Plugin> {
    let saved = cfg.and_then(|c| c.agent_binding(agent)).map(|b| &b.args);
    let raw_from = parsed.raw_from.unwrap_or(parsed.passthrough.len());
    let typed = parsed.passthrough.iter().take(raw_from);
    let off = parsed.flag_true("skills-off")
        || typed
            .chain(saved.into_iter().flatten())
            .any(|a| matches!(a.as_str(), "--no-skills" | "--skills-off" | "-ns"));
    if off || !skills::supports(agent) {
        return None;
    }
    let plugin = skills::find(cfg.and_then(|c| c.skills.as_deref()), home?)?;
    #[cfg(feature = "native")]
    if agent == "claude" && plugin.is_bundled() && crate::claude_settings::has_anyrouter_plugin(env)
    {
        return None;
    }
    #[cfg(not(feature = "native"))]
    let _ = env;
    Some(plugin)
}

fn apple_chat_only(agent: &str) -> String {
    format!("{APPLE_MODEL_ID} runs only in anyr chat; launching {agent} with anyrouter/auto")
}

pub(crate) fn launch(
    tool_name: &str,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    headless: Option<Headless>,
) -> Result<i32, String> {
    // `--preset <slug>` launches with the model id `@preset/<slug>`.
    let preset_args = crate::cmd::presets::launch_args(parsed)?;
    let preset_slug = preset_args.as_ref().map(|(_, slug)| slug.clone());
    let parsed = preset_args.as_ref().map_or(parsed, |(next, _)| next);
    let path = config_path(parsed, env);
    let existing = load_config(&path)?;
    let stored = existing
        .as_ref()
        .and_then(|c| profile_for_agent(c, &parsed.flags, env, tool_name));
    // Reject a known Decisions model before acquiring a key or spawning a chat
    // agent. The explicit flag path is important for non-interactive callers:
    // they should get the routing error, not a login prompt first.
    let guard_profile = match stored {
        Some(profile) => profile.clone(),
        None => default_profile_for_env(Some(&resolve_base_url(&parsed.flags, None)?), None),
    };
    let guard_model =
        resolve_launch_model(&parsed.flags, existing.as_ref(), &guard_profile, tool_name);
    if is_systemone_model(&guard_model) {
        return Err(chat_model_error(&guard_model, tool_name));
    }
    // On-device is chat-only: an explicit pick is an error, a saved default is
    // swapped for auto below.
    if guard_model == APPLE_MODEL_ID && get_string_flag(&parsed.flags, "model").is_some() {
        return Err(crate::exit::tag(2, apple_chat_only(tool_name)));
    }
    let team = team::resolve(&parsed.flags, existing.as_ref(), tool_name);
    for (role, id) in team.members() {
        if is_systemone_model(id) {
            return Err(chat_model_error(id, tool_name));
        }
        if id == APPLE_MODEL_ID {
            return Err(crate::exit::tag(
                2,
                format!(
                    "{APPLE_MODEL_ID} runs only in anyr chat; choose another {} model",
                    role.name()
                ),
            ));
        }
    }
    if !term::machine_output(parsed, env) && team::supports(tool_name) {
        let known = team::roles(tool_name);
        for role in team::Role::ALL.iter().filter(|r| !known.contains(r)) {
            if get_string_flag(&parsed.flags, role.name()).is_some() {
                eprintln!(
                    "{} {tool_name} has no place for a {role} model; ignoring --{role}",
                    term::dim("note:"),
                    role = role.name()
                );
            }
        }
    }
    // Keys from `--key` or ANYROUTER_API_KEY must never reach config.yaml:
    // they stay in the process env only. `anyr login` is the only path that
    // writes a key to disk (and it does so through `persist_login` below).
    let (key, ephemeral_key) = if let Some((key, source)) =
        resolve_launch_key(&parsed.flags, env, existing.as_ref(), tool_name)
    {
        (key, matches!(source, KeySource::Flag | KeySource::Env))
    } else {
        let base = resolve_base_url(&parsed.flags, stored)?;
        let acquired = acquire_api_key(&parsed.flags, env, &base, Some(tool_name))?;
        persist_login(parsed, env, &acquired.api_key, &acquired.source)?;
        (acquired.api_key, false)
    };
    let existing = load_config(&path)?;
    let stored = existing
        .as_ref()
        .and_then(|c| profile_for_agent(c, &parsed.flags, env, tool_name));
    let base = resolve_base_url(&parsed.flags, stored)?;
    let profile_name = get_string_flag(&parsed.flags, "profile")
        .or_else(|| env.get("ANYROUTER_PROFILE").cloned())
        .or_else(|| existing.as_ref().map(|c| c.active_profile.clone()))
        .unwrap_or_else(|| DEFAULT_PROFILE.to_string());
    let mut profile = stored
        .cloned()
        .unwrap_or_else(|| default_profile_for_env(Some(&base), Some(&key)));
    profile.base_url = Some(base.clone());
    let aliases_changed = apply_claude_alias_flags(&mut profile, parsed);
    let tool = resolve_tool(existing.as_ref(), tool_name)?;
    // A missing agent ends the run before any gateway request when nothing can
    // prompt for or run the installer.
    if !parsed.flag_true("dry-run") && !parsed.flag_true("install") && term::agent_mode(parsed, env)
    {
        let command = get_string_flag(&parsed.flags, "command-path")
            .or_else(|| env_command_path(tool_name, env))
            .unwrap_or_else(|| tool.command.clone());
        ensure_tool_installed(tool_name, &command, Install::Never)?;
    }
    let mut routing = existing
        .as_ref()
        .and_then(|c| c.agent_binding(tool_name))
        .map(|b| b.routing.clone())
        .unwrap_or_default();
    let mut requested = resolve_launch_model(&parsed.flags, existing.as_ref(), &profile, tool_name);
    let notice = (requested == APPLE_MODEL_ID).then(|| {
        requested = "anyrouter/auto".to_string();
        apple_chat_only(tool_name)
    });
    if let Some(n) = &notice {
        eprintln!("{} {n}", term::dim("note:"));
    }
    let requested = apply_model_id_routing(&requested, &mut routing);
    let quiet = term::machine_output(parsed, env);
    let spot = CacheSpot {
        dir: path.parent(),
        dry_run: parsed.flag_true("dry-run"),
    };
    // A cold launch asks for the catalog, the MCP setting and a `--preset`
    // check at the same time. An agent that lists models still needs the
    // catalog when the model itself is a preset and was not looked up.
    let prefetch = prefetch_catalog(tool_name, &requested, env, &spot, &base, &key);
    if prefetch && !quiet {
        eprintln!("{} loading the model list", term::dim("anyr:"));
    }
    let probe_model = requested.clone();
    let probe = !spot.dry_run
        && preset_slug.is_none()
        && catalog_lookup_enabled(env)
        && env
            .get("ANYR_NO_PREFLIGHT")
            .is_none_or(|v| v.is_empty() || v == "0")
        && !is_auto_model(&probe_model);
    // Only a dry run with no preset keeps to one thread. Anything that may ask
    // the gateway stays where it was: the last failed request id is per thread.
    let apart = !spot.dry_run || preset_slug.is_some();
    // The list takes the new thread, so every check stays on the one it was on.
    let ((probed, (verified, (mut resolved, mcp_decision))), list) = both_if(
        prefetch,
        || {
            both_if(
                apart,
                || -> Result<(), String> {
                    if !probe {
                        return Ok(());
                    }
                    #[cfg(feature = "native")]
                    return crate::preflight::probe(&base, &key, tool_name, &probe_model);
                    #[cfg(not(feature = "native"))]
                    Ok(())
                },
                || {
                    both_if(
                        apart,
                        || match &preset_slug {
                            Some(slug) => crate::cmd::presets::verify_for_launch(
                                parsed, env, &base, &key, slug,
                            ),
                            None => Ok(()),
                        },
                        || {
                            // A dry run reads both from the caches on disk.
                            both_if(
                                !spot.dry_run,
                                || {
                                    resolve_session_model(
                                        &requested,
                                        &base,
                                        Some(&key),
                                        env,
                                        &spot,
                                        lists_models(tool_name),
                                    )
                                },
                                || {
                                    crate::mcp_wiring::decide(&crate::mcp_wiring::DecideInput {
                                        tool: tool_name,
                                        no_mcp_flag: parsed.flag_true("no-mcp"),
                                        config: existing.as_ref(),
                                        base: &base,
                                        key: &key,
                                        cache_dir: path.parent(),
                                        dry_run: parsed.flag_true("dry-run"),
                                    })
                                },
                            )
                        },
                    )
                },
            )
        },
        || {
            prefetch.then(|| {
                crate::launch_cache::catalog_for_list(spot.dir, &base, Some(&key), false, &|| {})
            })
        },
    );
    probed?;
    verified?;
    if let Some(list) = list {
        if resolved.catalog.is_none() {
            // An empty list is "nothing came back", not "ask again".
            resolved.refresh = resolved.refresh.take().or(list.refresh);
            resolved.catalog = Some(list.models.unwrap_or_default());
        }
    }
    let model = std::mem::take(&mut resolved.id);
    if !quiet {
        // These wait longer for the list and say so themselves.
        if resolved.lookup_failed && !lists_models(tool_name) {
            eprintln!(
                "{} the model lookup for {model} did not answer in time, so its context window is unknown; {tool_name} will use its default.",
                term::dim("anyr:")
            );
        }
        if let Some(notice) = crate::mcp_wiring::skipped_notice(&mcp_decision) {
            eprintln!("{notice}");
        }
    }
    // Kept separately: `resolved` is shadowed by the installed binary path
    // in both spawn branches, but the plan still needs the catalog window.
    let context_window = resolved.context_window;
    if is_systemone_model(&model) {
        return Err(chat_model_error(&model, tool_name));
    }
    let saved_effort = existing
        .as_ref()
        .and_then(|c| c.agent_binding(tool_name))
        .and_then(|b| b.effort.clone());
    let effort = normalize_effort(
        get_string_flag(&parsed.flags, "effort")
            .or(saved_effort)
            .as_deref(),
    )?;
    let model_mode = if is_auto_model(&model) {
        "auto"
    } else {
        "concrete"
    };
    // A copy: the team is this launch's, and `profile` can be saved below.
    let mut team_profile = profile.clone();
    team::claude::fill_slots(&mut team_profile, &team);
    let mut env_map = build_tool_env(BuildToolEnvInput {
        tool_name,
        tool: &tool,
        profile: &team_profile,
        api_key: &key,
        model: &model,
        effort: effort.as_deref(),
        context_window: resolved.context_window,
        min_context: routing.min_context,
        model_map: None,
    });
    let is_preset = |(_, id): (_, &str)| is_virtual_preset(id) || is_user_preset(id);
    // Discovery remaps a preset id onto a catalog model, a role's included.
    if tool_name == "claude" && team.members().any(is_preset) {
        env_map.insert(
            "CLAUDE_CODE_ENABLE_GATEWAY_MODEL_DISCOVERY".into(),
            "0".into(),
        );
    }
    apply_routing_env(&mut env_map, &routing, tool_name);
    // An `anyr` the agent runs itself must not update or print mid-session.
    env_map.insert(crate::autoupdate::ENV_LAUNCHER_CHILD.into(), "1".into());
    let command = get_string_flag(&parsed.flags, "command-path")
        .or_else(|| env_command_path(tool_name, env))
        .unwrap_or_else(|| tool.command.clone());
    let mut plugin = session_skills(tool_name, parsed, env, existing.as_ref(), spot.dir);
    if let Some(Err(e)) = plugin
        .as_ref()
        .filter(|_| !spot.dry_run)
        .map(|p| p.unpack())
    {
        if !quiet {
            eprintln!(
                "{} could not unpack AnyRouter's skills: {e}",
                term::dim("note:")
            );
        }
        plugin = None;
    }
    if tool_name == "pi" {
        let catalog = catalog_or_selected(&mut resolved, &spot, &base, &key, quiet, "pi");
        prepare_pi_wrapper(&mut env_map, &path, &profile, &tool, &model, &catalog)?;
    }
    if let Some(var) = crate::spawn::inline_config_env(tool_name) {
        let catalog = if catalog_lookup_enabled(env) {
            catalog_or_selected(&mut resolved, &spot, &base, &key, quiet, tool_name)
        } else {
            Vec::new()
        };
        if let Some(text) = env_map.get_mut(var) {
            *text = team::opencode::configure(text, &team, &catalog);
        }
    }
    if tool_name == "grok" {
        let user_home = grok_user_home(&|k| env.get(k).cloned());
        let skills = plugin.as_ref().map(|p| p.skills_dir());
        prepare_grok_home(
            &mut env_map,
            &path,
            &key,
            user_home.as_deref(),
            &model,
            skills.as_deref(),
        )?;
    }
    let mut args = Vec::new();
    args.extend(provider_args_for(tool_name, &profile));
    let user_picked_model = tool_name == "kilo"
        && parsed
            .passthrough
            .iter()
            .any(|a| a == "-m" || a == "--model" || a.starts_with("--model="));
    if !user_picked_model {
        args.extend(model_args_for(
            tool_name,
            &model,
            model_mode,
            context_window,
        ));
    }
    if tool_name == "grok" {
        let home = crate::spawn::grok_home_dir(&path);
        team::grok::configure(&home, &team, &tool_base_url(&profile, &tool))?;
    }
    // Wire the AnyRouter MCP gateway in when the workspace asks for it.
    let mcp = crate::mcp_wiring::apply(
        &crate::mcp_wiring::ApplyInput {
            tool: tool_name,
            decision: &mcp_decision,
            key: &key,
            env,
            config_path: &path,
            dry_run: parsed.flag_true("dry-run"),
        },
        &mut args,
        &mut env_map,
    );
    if tool_name == "crush" {
        let catalog = if catalog_lookup_enabled(env) {
            catalog_or_selected(&mut resolved, &spot, &base, &key, quiet, "crush")
        } else {
            Vec::new()
        };
        let user_dir = crush_user_dir(&|k| env.get(k).cloned());
        let mcp_url = match &mcp_decision {
            crate::mcp_wiring::Decision::On { url } => Some(url.as_str()),
            _ => None,
        };
        prepare_crush_config(
            &mut env_map,
            &path,
            &profile,
            &tool,
            &model,
            team.get(team::Role::Fast),
            &catalog,
            user_dir.as_deref(),
            mcp_url,
            plugin.as_ref().map(|p| p.skills_dir()).as_deref(),
        )?;
    }
    let mut agent_args = Vec::new();
    // Saved `launcher.<agent>.args` come after the mapped portable switches and
    // before headless and user args, so the user's own flags come last and win.
    if let Some(binding) = existing.as_ref().and_then(|c| c.agent_binding(tool_name)) {
        agent_args.extend(binding.args.iter().cloned());
    }
    // Written only once the binary is found, so a missing fx leaves ~/.fx alone.
    let fx_settings = if tool_name == "fx" {
        let settings = fx_settings_path(&|k| env.get(k).cloned())
            .ok_or("fx keeps its settings in $HOME/.fx; set HOME.")?;
        let loaded = if catalog_lookup_enabled(env) {
            take_catalog(&mut resolved, &spot, &base, &key, quiet)
        } else {
            Some(Vec::new())
        };
        let mut connection = fx_connection(
            &tool_base_url(&profile, &tool),
            &tool.auth_env,
            &model,
            loaded.as_deref().unwrap_or_default(),
        );
        if loaded.is_none() {
            // Keep what an earlier launch listed rather than shrink `/model`.
            let previous = crate::spawn::fx_listed_models(&settings);
            if !quiet && !spot.dry_run {
                let from = if previous.is_empty() {
                    "the model list is unavailable; fx lists only the selected model."
                } else {
                    "the model list is unavailable; fx keeps the list from the last launch."
                };
                eprintln!("{} {from}", term::dim("anyr:"));
            }
            crate::spawn::fx_keep_listed_models(&mut connection, previous);
        }
        Some((settings, connection))
    } else {
        None
    };
    let fx_ready = |resolved: &str| -> Result<(), String> {
        let Some((settings, connection)) = &fx_settings else {
            return Ok(());
        };
        check_fx_version(fx_version(resolved).as_deref())?;
        prepare_fx_settings(settings, connection, false).map(|_| ())
    };
    if let Some(h) = &headless {
        agent_args.extend(h.args.clone());
        env_map.extend(h.extra_env.iter().cloned());
    }
    let raw_from = agent_args.len() + parsed.raw_from.unwrap_or(parsed.passthrough.len());
    agent_args.extend(parsed.passthrough.clone());
    let mut lead = Vec::new();
    if let Some(effort) = &effort {
        lead.push(("effort", Some(effort.clone())));
    }
    if parsed.flag_true("yolo") || tool.extra_flag("yolo") {
        lead.push(("yolo", None));
    }
    for switch in ["skills-off", "tools-off"] {
        if parsed.flag_true(switch) {
            lead.push((switch, None));
        }
    }
    let mapped = crate::cmd::portable::apply(tool_name, &lead, &agent_args, raw_from)?;
    if !term::machine_output(parsed, env) {
        for notice in &mapped.notices {
            eprintln!("{} {notice}", term::dim("note:"));
        }
    }
    args.extend(mapped.args);
    env_map.extend(
        mapped
            .env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string())),
    );
    // A process id panics in a wasm build, which never launches anything.
    #[cfg(feature = "native")]
    let run_id = std::process::id();
    #[cfg(not(feature = "native"))]
    let run_id = 0;
    let run_dir = path
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join("run")
        .join(run_id.to_string());
    let main = model_id_for_tool(tool_name, &model, routing.min_context);
    #[cfg(feature = "native")]
    let own_picker = crate::claude_settings::own_picker(env);
    #[cfg(not(feature = "native"))]
    let own_picker = None;
    let no_team = team::Team::default();
    let rendered = team::claude::render(team::claude::Input {
        team: if tool_name == "claude" {
            &team
        } else {
            &no_team
        },
        main: &main,
        args,
        own_picker,
        run_dir: &run_dir,
    });
    let rendered = match tool_name {
        "codex" => team::codex::render(&team, &run_dir, rendered.args),
        _ => rendered,
    };
    let mut args = rendered.args;
    if !quiet {
        for notice in &rendered.notices {
            eprintln!("{} {notice}", term::dim("note:"));
        }
    }
    if let Some(ours) = &plugin {
        let major = (tool_name == "opencode")
            .then(|| crate::install::resolve_executable(&command))
            .flatten()
            .and_then(|path| crate::launch_cache::opencode_major(spot.dir, &path));
        if let Err(why) = ours.attach(tool_name, &run_dir, major, env, &mut args, &mut env_map) {
            if !quiet {
                eprintln!("{} {why}", term::dim("note:"));
            }
            plugin = None;
        }
    }
    let banner = (!team.is_empty() || plugin.is_some()).then(|| {
        team::banner(
            tool_name,
            &team,
            &main,
            matches!(mcp_decision, crate::mcp_wiring::Decision::On { .. }),
            plugin.as_ref().map_or(0, |p| p.skills),
        )
    });
    let unset: &[&str] = if tool_name == "grok" {
        GROK_UNSET_ENV
    } else {
        &[]
    };
    if parsed.flag_true("dry-run") {
        if tool_name == "opencode" {
            if let Some(path) = crate::install::resolve_executable(&command) {
                args = opencode_standalone_args(
                    &args,
                    crate::launch_cache::opencode_major(spot.dir, &path),
                );
            }
        }
        if dry_run_json_requested(parsed, env) {
            let fx_preview = if let Some((settings, connection)) = &fx_settings {
                Some(prepare_fx_settings(settings, connection, true)?)
            } else {
                None
            };
            let plan = plan(PlanInput {
                tool_name,
                profile: &profile_name,
                command: &command,
                args: &args,
                env: &env_map,
                model: &model,
                base_url: &base,
                key: &key,
                effort: effort.as_deref(),
                context_window,
                unset,
                mcp_decision: &mcp_decision,
                mcp_summary: &mcp.summary,
                fx_preview: fx_preview.as_deref(),
                notice: notice.as_deref(),
                banner: banner.as_ref().map_or(&[], |lines| lines),
                agent_mode: term::agent_mode(parsed, env),
                dry_run: true,
                auth_failed: false,
            });
            crate::cmd::view::print_json(
                &serde_json::from_str::<serde_json::Value>(&plan.to_json()).unwrap_or_default(),
            );
            return Ok(settle(&plan).code());
        }
        println!("{}", render_dry_run(&command, &args, &env_map));
        // A concrete model is written into Grok's model table and
        // GROK_MODELS_BASE_URL is removed (that variable makes Grok fetch
        // `{base}/models`). Print the table's endpoint so a dry-run still
        // shows where the launch points.
        #[cfg(feature = "native")]
        if tool_name == "grok" && !env_map.contains_key("GROK_MODELS_BASE_URL") {
            if let Some(url) =
                std::fs::read_to_string(crate::spawn::grok_home_dir(&path).join("config.toml"))
                    .ok()
                    .as_deref()
                    .and_then(crate::spawn::grok_model_table_base_url)
            {
                println!("config: base_url={}", crate::key::hide_url_password(&url));
            }
        }
        println!("{}", mcp.summary);
        if let Some((settings, connection)) = &fx_settings {
            println!("{}", prepare_fx_settings(settings, connection, true)?);
        }
        for line in banner.iter().flatten() {
            println!("{line}");
        }
        return Ok(0);
    }
    let scripted = term::agent_mode(parsed, env);
    if headless.is_none() && !scripted {
        if let Some(hint) = crate::mcp_wiring::unsupported_hint(tool_name, &mcp_decision) {
            eprintln!("{hint}");
        }
    }
    let install = if parsed.flag_true("install") {
        Install::Yes
    } else if scripted {
        Install::Never
    } else {
        Install::Ask
    };
    if headless.is_some() {
        crate::api::confirm(
            parsed,
            &format!(
                "Run {tool_name} headlessly with model {model}? An agent run can make many model calls."
            ),
        )?;
        let resolved = ensure_tool_installed(tool_name, &command, install)?;
        fx_ready(&resolved)?;
        let _run_dir = write_run_dir(&run_dir, &rendered.files, tool_name, plugin.as_ref())?;
        if tool_name == "opencode" {
            args = opencode_standalone_args(
                &args,
                crate::launch_cache::opencode_major(spot.dir, &resolved),
            );
        }
        check_ready(
            tool_name,
            &profile_name,
            &resolved,
            &args,
            &env_map,
            &key,
            &model,
            &base,
            effort.as_deref(),
            context_window,
            unset,
            &mcp_decision,
            &mcp.summary,
            term::agent_mode(parsed, env),
        )?;
        return Ok(run_agent(
            tool_name,
            &resolved,
            &args,
            env,
            &env_map,
            unset,
            &parsed.passthrough,
            parsed.raw_from.unwrap_or(parsed.passthrough.len()),
        ));
    }
    let resolved = ensure_tool_installed(tool_name, &command, install)?;
    fx_ready(&resolved)?;
    // Persist on top of the existing config when there is one; a fresh setup
    // (no config yet) gets one so last_tool and the model are remembered.
    let mut cfg = existing.clone().unwrap_or_else(|| crate::config::Config {
        active_profile: DEFAULT_PROFILE.into(),
        ..crate::config::Config::default()
    });
    // First launch on this machine: no stored profile yet — seed one from
    // what this launch resolved so base URL, model and last tool stick. An
    // ephemeral (--key / env) key is dropped here on purpose: only the login
    // flow persists secrets to disk.
    cfg.profiles
        .entry(cfg.active_profile.clone())
        .or_insert_with(|| {
            let mut seeded = profile.clone();
            if ephemeral_key {
                seeded.api_key = None;
            }
            seeded
        });
    cfg.last_tool = Some(tool_name.to_string());
    if aliases_changed {
        if let Some(p) = cfg.profiles.get_mut(&cfg.active_profile) {
            p.claude_haiku = profile.claude_haiku.clone();
            p.claude_sonnet = profile.claude_sonnet.clone();
            p.claude_opus = profile.claude_opus.clone();
            p.claude_fable = profile.claude_fable.clone();
        }
    }
    // Remember the model this launch used as the session default, so a bare
    // `{bin} claude` next time starts with it. Also pin it on this agent so a
    // later grok launch does not inherit claude's model.
    // A preset launch is one-off: it never becomes the saved default model.
    let flag_model = get_string_flag(&parsed.flags, "model").filter(|_| preset_slug.is_none());
    if let Some(flag_model) = flag_model {
        let id = catalog_model_id(&flag_model);
        if let Some(p) = cfg.profiles.get_mut(&cfg.active_profile) {
            p.default_model = Some(display_model_id(&id));
        }
        let setting = Setting::Model(tool_name.to_string());
        let _ = settings::set(&mut cfg, &setting.key(), &setting, Some(&id));
    }
    let _ = write_config(&cfg, &path);
    if tool_name == "opencode" {
        args = opencode_standalone_args(
            &args,
            crate::launch_cache::opencode_major(spot.dir, &resolved),
        );
    }
    check_ready(
        tool_name,
        &profile_name,
        &resolved,
        &args,
        &env_map,
        &key,
        &model,
        &base,
        effort.as_deref(),
        context_window,
        unset,
        &mcp_decision,
        &mcp.summary,
        term::agent_mode(parsed, env),
    )?;
    let _run_dir = write_run_dir(&run_dir, &rendered.files, tool_name, plugin.as_ref())?;
    if !scripted {
        for line in banner.iter().flatten() {
            eprintln!("{}", term::dim(line));
        }
    }
    // Stage a new build while the agent runs; it applies on the next start,
    // so the running agent is never disturbed. Headless runs skip this: they
    // are short and non-interactive.
    #[cfg(feature = "native")]
    let _check_ticker = crate::autoupdate::spawn_periodic_check(env.clone());
    Ok(run_agent(
        tool_name,
        &resolved,
        &args,
        env,
        &env_map,
        unset,
        &parsed.passthrough,
        parsed.raw_from.unwrap_or(parsed.passthrough.len()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp_wiring::Decision;

    const KEY: &str = "sk-ar-v1-testsecret0123456789abcd";

    #[allow(clippy::too_many_arguments)]
    fn facts<'a>(
        tool: &'a str,
        profile: &'a str,
        command: &'a str,
        args: &'a [String],
        env: &'a BTreeMap<String, String>,
        model: &'a str,
        base: &'a str,
        key: &'a str,
        mcp: &'a Decision,
        agent_mode: bool,
        dry_run: bool,
    ) -> PlanInput<'a> {
        PlanInput {
            tool_name: tool,
            profile,
            command,
            args,
            env,
            model,
            base_url: base,
            key,
            effort: Some("high"),
            context_window: Some(200_000),
            unset: &["ANYROUTER_API_KEY"],
            mcp_decision: mcp,
            mcp_summary: "MCP gateway: on",
            fx_preview: None,
            notice: None,
            banner: &[],
            agent_mode,
            dry_run,
            auth_failed: false,
        }
    }

    /// (Person, Script) x (flag, env, config, profile) x (dry-run, real).
    /// `plan()` is pure: the same facts always give the same plan, and no
    /// branch changes the exit decision for a fully resolved launch.
    #[test]
    fn plan_matrix_preserves_gathered_facts_for_every_case() {
        let args = vec!["--model".to_string(), "openai/gpt-5".to_string()];
        let mut env = BTreeMap::new();
        env.insert("ANYROUTER_API_KEY".into(), KEY.into());
        env.insert("HOME".into(), "/home/person".into());
        let mcp_on = Decision::On {
            url: "https://anyrouter.dev/mcp".into(),
        };
        let mcp_off = Decision::Off("no workspace".into());

        for (who, interactive) in [("person", false), ("script", true)] {
            for source in ["flag", "env", "config", "profile"] {
                for (dry_run, mcp) in [(true, &mcp_on), (false, &mcp_off)] {
                    let profile = format!("{who}-{source}");
                    let planned = plan(facts(
                        "claude",
                        &profile,
                        "/usr/bin/claude",
                        &args,
                        &env,
                        "openai/gpt-5",
                        "https://anyrouter.dev/api/v1",
                        KEY,
                        mcp,
                        interactive,
                        dry_run,
                    ));
                    assert_eq!(planned.tool_name, "claude");
                    assert_eq!(planned.profile, profile);
                    assert_eq!(planned.command, "/usr/bin/claude");
                    assert_eq!(planned.args, args);
                    assert_eq!(planned.env, env);
                    assert_eq!(planned.model, "openai/gpt-5");
                    assert_eq!(planned.base_url, "https://anyrouter.dev/api/v1");
                    assert_eq!(planned.mcp_decision, *mcp);
                    assert_eq!(planned.agent_mode, interactive);
                    assert_eq!(planned.effort.as_deref(), Some("high"));
                    assert_eq!(planned.context_window, Some(200_000));
                    assert_eq!(planned.unset, vec!["ANYROUTER_API_KEY"]);
                    assert!(planned.dry_run == dry_run);
                    assert!(!planned.key_masked.contains(KEY));
                    assert_eq!(settle(&planned), Need::Ready);
                    assert_eq!(settle(&planned).code(), 0);
                }
            }
        }
    }

    #[test]
    fn settle_maps_unmet_needs_to_the_documented_codes() {
        let args: Vec<String> = vec![];
        let env = BTreeMap::new();
        let base = facts(
            "claude",
            "default",
            "/usr/bin/claude",
            &args,
            &env,
            "openai/gpt-5",
            "https://anyrouter.dev/api/v1",
            KEY,
            &Decision::Unchecked,
            true,
            false,
        );
        assert_eq!(settle(&plan(base)).code(), 0);

        let mut no_key = base;
        no_key.key = "";
        assert_eq!(settle(&plan(no_key)), Need::KeySetup);
        assert_eq!(settle(&plan(no_key)).code(), crate::exit::AUTH);

        let no_command = PlanInput {
            command: "",
            ..base
        };
        assert_eq!(
            settle(&plan(no_command)).code(),
            crate::exit::AGENT_NOT_INSTALLED
        );

        let auth = PlanInput {
            auth_failed: true,
            ..base
        };
        assert_eq!(settle(&plan(auth)), Need::Auth);
        assert_eq!(settle(&plan(auth)).code(), crate::exit::AUTH);

        let no_model = PlanInput { model: "", ..base };
        assert_eq!(settle(&plan(no_model)), Need::Unsupported);
        assert_eq!(settle(&plan(no_model)).code(), crate::exit::ERROR);

        let no_base = PlanInput {
            base_url: "",
            ..base
        };
        assert_eq!(settle(&plan(no_base)).code(), crate::exit::ERROR);
    }

    /// The dry-run output renders from the plan and redacts every secret.
    #[test]
    fn plan_json_matches_the_dry_run_contract_and_redacts_secrets() {
        let args = vec!["--model".to_string(), KEY.to_string()];
        let mut env = BTreeMap::new();
        env.insert("ANYROUTER_API_KEY".into(), KEY.into());
        let mut planned = plan(facts(
            "claude",
            "default",
            "/usr/bin/claude",
            &args,
            &env,
            "openai/gpt-5",
            "https://anyrouter.dev/api/v1",
            KEY,
            &Decision::Unchecked,
            true,
            true,
        ));
        planned.fx_preview = Some(format!("fx config with {KEY}"));
        let json = planned.to_json();
        assert!(!json.contains(KEY), "{json}");
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["agent"], "claude");
        assert_eq!(v["command"], "/usr/bin/claude");
        assert_eq!(v["model"], "openai/gpt-5");
        assert_eq!(v["base_url"], "https://anyrouter.dev/api/v1");
        assert_eq!(v["dry_run"], true);
        assert_eq!(v["agent_mode"], true);
        assert_eq!(v["effort"], "high");
        assert_eq!(v["context_window"], 200_000);
        assert_eq!(v["unset"], serde_json::json!(["ANYROUTER_API_KEY"]));
        assert!(v.get("key_masked").is_some());
        assert!(v.get("mcp").is_some());
        assert!(v.get("fx_settings").is_some());
        // Every env value is redacted by name AND by content.
        let env_obj = v["env"].as_object().unwrap();
        assert!(env_obj.contains_key("ANYROUTER_API_KEY"));
        assert!(!format!("{env_obj:?}").contains(KEY));
    }
}
