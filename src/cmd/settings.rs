//! `anyr config get|set|unset <key>`: launcher and update settings by one
//! dotted name each. Values live in the existing `config.yaml` fields, which
//! the TypeScript CLI also reads, so no field is renamed.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::config::{load_config, Config, YamlValue};
use crate::parse::ParsedArgs;
use crate::team::{self, Role};

use crate::cmd::dispatch::{config_path, hint};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tier {
    Haiku,
    Sonnet,
    Opus,
    Fable,
}

const TIERS: &[(&str, Tier)] = &[
    ("haiku", Tier::Haiku),
    ("sonnet", Tier::Sonnet),
    ("opus", Tier::Opus),
    ("fable", Tier::Fable),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Setting {
    /// `launcher.agent` → `profiles.<active>.default_tool`
    DefaultAgent,
    /// `launcher.<agent>.model` → `agents.<id>.default_model`
    Model(String),
    /// `launcher.<agent>.effort` → `agents.<id>.effort`
    Effort(String),
    /// `launcher.<agent>.args` → `agents.<id>.args`
    Args(String),
    /// `launcher.<agent>.yolo` → `tools.<id>.yolo`
    Yolo(String),
    /// `launcher.<agent>.account` → `agents.<id>.profile`
    Account(String),
    /// `launcher.<agent>.exacto` → `agents.<id>.provider.sort`
    Exacto(String),
    /// `launcher.<agent>.tools` → `agents.<id>.require_params`
    Tools(String),
    /// `launcher.<agent>.context_1m` → `agents.<id>.min_context`
    Context1m(String),
    /// `launcher.claude.<tier>` → `profiles.<active>.claude_<tier>`
    ClaudeTier(Tier),
    /// `launcher.team.<role>` → `team.<role>`
    TeamRole(Role),
    /// `launcher.<agent>.<role>` → `agents.<id>.<role>`
    AgentRole(String, Role),
    /// `launcher.skills` → `skills`
    Skills,
    /// `launcher.mcp_auto` → `mcp.auto`
    McpAuto,
    /// `launcher.show_uninstalled` → `show_uninstalled`
    ShowUninstalled,
    /// `update.auto` → `auto_update`
    UpdateAuto,
    /// `update.channel` → `channel`
    UpdateChannel,
}

const KEYS_HELP: &str =
    "launcher.agent, launcher.<agent>.model, launcher.<agent>.effort, launcher.<agent>.args, \
launcher.<agent>.yolo, launcher.<agent>.account, launcher.<agent>.exacto, \
launcher.<agent>.tools, launcher.<agent>.context_1m, launcher.claude.{haiku,sonnet,opus,fable}, \
launcher.team.{think,code,fast}, launcher.<agent>.{think,code,fast}, launcher.skills, \
launcher.mcp_auto, launcher.show_uninstalled, update.auto, update.channel";

impl Setting {
    /// The dotted name `config set` takes for this setting.
    pub(crate) fn key(&self) -> String {
        let field = |id: &str, f: &str| format!("launcher.{id}.{f}");
        match self {
            Setting::DefaultAgent => "launcher.agent".into(),
            Setting::Model(id) => field(id, "model"),
            Setting::Effort(id) => field(id, "effort"),
            Setting::Args(id) => field(id, "args"),
            Setting::Yolo(id) => field(id, "yolo"),
            Setting::Account(id) => field(id, "account"),
            Setting::Exacto(id) => field(id, "exacto"),
            Setting::Tools(id) => field(id, "tools"),
            Setting::Context1m(id) => field(id, "context_1m"),
            Setting::ClaudeTier(tier) => {
                let name = TIERS.iter().find(|(_, t)| t == tier).map_or("", |(n, _)| n);
                field("claude", name)
            }
            Setting::TeamRole(role) => field("team", role.name()),
            Setting::AgentRole(id, role) => field(id, role.name()),
            Setting::Skills => "launcher.skills".into(),
            Setting::McpAuto => "launcher.mcp_auto".into(),
            Setting::ShowUninstalled => "launcher.show_uninstalled".into(),
            Setting::UpdateAuto => "update.auto".into(),
            Setting::UpdateChannel => "update.channel".into(),
        }
    }
}

fn known_agent(id: &str) -> Option<String> {
    crate::agents::agent(id).map(|a| a.id.to_string())
}

fn agent_ids() -> String {
    crate::agents::IDS.join(", ")
}

pub(crate) fn parse_key(key: &str) -> Result<Setting, String> {
    let unknown = || hint(&format!("unknown setting \"{key}\"; settings: {KEYS_HELP}"));
    let parts: Vec<&str> = key.split('.').collect();
    Ok(match parts.as_slice() {
        ["launcher", "agent"] => Setting::DefaultAgent,
        ["launcher", "skills"] => Setting::Skills,
        ["launcher", "team", role] => Setting::TeamRole(Role::named(role).ok_or_else(unknown)?),
        ["launcher", "mcp_auto"] => Setting::McpAuto,
        ["launcher", "show_uninstalled"] => Setting::ShowUninstalled,
        ["update", "auto"] => Setting::UpdateAuto,
        ["update", "channel"] => Setting::UpdateChannel,
        ["launcher", "claude", tier] if TIERS.iter().any(|(n, _)| n == tier) => {
            Setting::ClaudeTier(TIERS.iter().find(|(n, _)| n == tier).unwrap().1)
        }
        ["launcher", agent, field] => {
            let id = known_agent(agent).ok_or_else(|| {
                hint(&format!(
                    "unknown agent \"{agent}\" in \"{key}\"; agents: {}",
                    agent_ids()
                ))
            })?;
            match *field {
                "model" => Setting::Model(id),
                "effort" => Setting::Effort(id),
                "args" => Setting::Args(id),
                "yolo" => Setting::Yolo(id),
                "account" => Setting::Account(id),
                "exacto" => Setting::Exacto(id),
                "tools" => Setting::Tools(id),
                "context_1m" => Setting::Context1m(id),
                // Only an agent that can run a team has roles to set.
                name => match Role::named(name).filter(|r| team::roles(&id).contains(r)) {
                    Some(role) => Setting::AgentRole(id, role),
                    None => return Err(unknown()),
                },
            }
        }
        _ => return Err(unknown()),
    })
}

fn tier_slot(p: &mut crate::config::Profile, tier: Tier) -> &mut Option<String> {
    match tier {
        Tier::Haiku => &mut p.claude_haiku,
        Tier::Sonnet => &mut p.claude_sonnet,
        Tier::Opus => &mut p.claude_opus,
        Tier::Fable => &mut p.claude_fable,
    }
}

/// The account whose profile holds Claude's tier models: the one Claude
/// launches with, which is its bound account when it has one, else the active
/// one. A launch reads the tiers from that profile, so the settings must too.
pub(crate) fn tier_account(cfg: &Config) -> String {
    cfg.agent_binding("claude")
        .and_then(|b| b.profile.as_deref())
        .map(str::trim)
        .filter(|name| cfg.profiles.contains_key(*name))
        .map_or_else(|| cfg.active_profile.clone(), str::to_string)
}

fn nonempty(v: Option<&str>) -> Option<String> {
    v.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// The stored value, or None when the setting is not set on this machine.
pub(crate) fn get(cfg: &Config, setting: &Setting) -> Option<String> {
    let profile = cfg.profiles.get(&cfg.active_profile);
    match setting {
        Setting::DefaultAgent => nonempty(profile.and_then(|p| p.default_tool.as_deref())),
        Setting::Model(id) => nonempty(
            cfg.agent_binding(id)
                .and_then(|b| b.default_model.as_deref()),
        ),
        Setting::Effort(id) => nonempty(cfg.agent_binding(id).and_then(|b| b.effort.as_deref())),
        Setting::Args(id) => cfg
            .agent_binding(id)
            .map(|b| b.args.join(" "))
            .filter(|s| !s.is_empty()),
        Setting::Yolo(id) => cfg
            .tools
            .get(id.as_str())
            .filter(|t| t.extra.contains_key("yolo"))
            .map(|t| t.extra_flag("yolo").to_string()),
        Setting::Account(id) => nonempty(cfg.agent_binding(id).and_then(|b| b.profile.as_deref())),
        Setting::Exacto(id) => routing_on(cfg, id, |r| r.wants_exacto()),
        Setting::Tools(id) => routing_on(cfg, id, |r| r.requires_tools()),
        Setting::Context1m(id) => routing_on(cfg, id, |r| r.requires_1m_context()),
        Setting::ClaudeTier(tier) => {
            let mut p = cfg.profiles.get(&tier_account(cfg)).cloned()?;
            tier_slot(&mut p, *tier)
                .clone()
                .and_then(|v| nonempty(Some(&v)))
        }
        Setting::TeamRole(role) => nonempty(cfg.team.get(*role)),
        Setting::AgentRole(id, role) => {
            nonempty(cfg.agent_binding(id).and_then(|b| b.team.get(*role)))
        }
        Setting::Skills => nonempty(cfg.skills.as_deref()),
        Setting::McpAuto => cfg.mcp_auto.map(|on| on.to_string()),
        Setting::ShowUninstalled => cfg.show_uninstalled.map(|on| on.to_string()),
        Setting::UpdateAuto => cfg.auto_update.map(|on| on.to_string()),
        Setting::UpdateChannel => nonempty(cfg.channel.as_deref()),
    }
}

fn routing_on(
    cfg: &Config,
    id: &str,
    on: impl Fn(&crate::config::RoutingConstraints) -> bool,
) -> Option<String> {
    cfg.agent_binding(id)
        .filter(|b| on(&b.routing))
        .map(|_| "true".to_string())
}

fn parse_bool(key: &str, value: &str) -> Result<bool, String> {
    match value.trim().to_ascii_lowercase().as_str() {
        "true" | "on" | "yes" | "1" => Ok(true),
        "false" | "off" | "no" | "0" => Ok(false),
        _ => Err(hint(&format!("{key} takes true or false, not \"{value}\""))),
    }
}

/// Store `value`, or clear the setting when `value` is None.
pub(crate) fn set(
    cfg: &mut Config,
    key: &str,
    setting: &Setting,
    value: Option<&str>,
) -> Result<(), String> {
    let value = value.map(str::trim);
    let active = cfg.active_profile.clone();
    match setting {
        Setting::DefaultAgent => {
            let agent = match value {
                Some(v) => Some(known_agent(v).ok_or_else(|| {
                    hint(&format!("unknown agent \"{v}\"; agents: {}", agent_ids()))
                })?),
                None => None,
            };
            cfg.profiles.entry(active).or_default().default_tool = agent;
        }
        Setting::Model(id) => {
            // WHY: `set` pins what the user typed, auto included, so an agent can
            // opt out of a shared default. Only `unset` returns to inheriting.
            cfg.agent_binding_mut(id).default_model = saved_model(value);
        }
        Setting::Effort(id) => {
            let effort = crate::spawn::normalize_effort(value.filter(|v| !v.is_empty()))
                .map_err(|e| hint(&e.replace("--effort", key)))?;
            cfg.agent_binding_mut(id).effort = effort;
        }
        Setting::Args(id) => {
            cfg.agent_binding_mut(id).args =
                value.map(crate::config::split_args).unwrap_or_default();
        }
        Setting::Yolo(id) => {
            let on = value.map(|v| parse_bool(key, v)).transpose()?;
            let tool = cfg.tools.entry(id.clone()).or_insert_with(|| {
                crate::spawn::resolve_tool(None, id).unwrap_or_else(|_| Default::default())
            });
            match on {
                Some(on) => {
                    tool.extra.insert("yolo".into(), YamlValue::Bool(on));
                }
                None => {
                    tool.extra.remove("yolo");
                }
            }
        }
        Setting::Account(id) => {
            if let Some(name) = value {
                if !cfg.profiles.contains_key(name) {
                    let known: Vec<&str> = cfg.profiles.keys().map(String::as_str).collect();
                    return Err(hint(&format!(
                        "account \"{name}\" was not found; accounts: {}",
                        known.join(", ")
                    )));
                }
            }
            cfg.agent_binding_mut(id).profile = value.map(str::to_string);
        }
        // Turning a field off clears only what it turns on, so a hand-written
        // `sort: price` or `min_context: 500000` survives `exacto false`.
        Setting::Exacto(id) => {
            let on = value
                .map(|v| parse_bool(key, v))
                .transpose()?
                .unwrap_or(false);
            let routing = &mut cfg.agent_binding_mut(id).routing;
            if on || routing.wants_exacto() {
                routing.set_exacto(on);
            }
        }
        Setting::Tools(id) => {
            let on = value
                .map(|v| parse_bool(key, v))
                .transpose()?
                .unwrap_or(false);
            cfg.agent_binding_mut(id).routing.set_require_tools(on);
        }
        Setting::Context1m(id) => {
            let on = value
                .map(|v| parse_bool(key, v))
                .transpose()?
                .unwrap_or(false);
            let routing = &mut cfg.agent_binding_mut(id).routing;
            if on || routing.requires_1m_context() {
                routing.set_require_1m(on);
            }
        }
        Setting::ClaudeTier(tier) => {
            let account = tier_account(cfg);
            let profile = cfg.profiles.entry(account).or_default();
            *tier_slot(profile, *tier) = value.filter(|v| !v.is_empty()).map(str::to_string);
        }
        Setting::TeamRole(role) => cfg.team.set(*role, saved_model(value)),
        Setting::AgentRole(id, role) => {
            let model = saved_model(value);
            cfg.agent_binding_mut(id).team.set(*role, model);
        }
        Setting::Skills => {
            cfg.skills = value
                .filter(|v| !v.is_empty())
                .map(|v| match v {
                    "off" => Ok(v.to_string()),
                    dir => team::skills::absolute_dir(dir).map_err(|e| hint(&e)),
                })
                .transpose()?;
        }
        Setting::McpAuto => cfg.mcp_auto = value.map(|v| parse_bool(key, v)).transpose()?,
        Setting::ShowUninstalled => {
            cfg.show_uninstalled = value.map(|v| parse_bool(key, v)).transpose()?
        }
        Setting::UpdateAuto => cfg.auto_update = value.map(|v| parse_bool(key, v)).transpose()?,
        Setting::UpdateChannel => {
            cfg.channel = match value {
                Some(ch @ ("stable" | "beta")) => Some(ch.to_string()),
                Some(other) => {
                    return Err(hint(&format!(
                        "update.channel is stable or beta, not \"{other}\""
                    )))
                }
                None => None,
            }
        }
    }
    cfg.prune_empty_agents();
    Ok(())
}

/// A model as it is saved: its catalog id, with `auto` spelled out.
fn saved_model(value: Option<&str>) -> Option<String> {
    value
        .filter(|m| !crate::spawn::catalog_model_id(m).is_empty())
        .map(crate::spawn::display_model_id)
}

/// Where the model an agent launches with comes from.
pub(crate) fn launch_model(cfg: &Config, agent: &str) -> (String, &'static str) {
    if let Some(m) = get(cfg, &Setting::Model(agent.to_string())) {
        return (m, "agent");
    }
    let profile = cfg.profiles.get(&cfg.active_profile);
    match profile.and_then(|p| nonempty(p.default_model.as_deref())) {
        Some(m) => (m, "account"),
        None => (crate::config::DEFAULT_MODEL.to_string(), "default"),
    }
}

/// The launcher section of `anyr config --json`.
pub(crate) fn launcher_json(cfg: &Config) -> Value {
    let mut agents = serde_json::Map::new();
    // `extend` inserts one by one; `collect` would compile in a sort.
    agents.extend(crate::agents::IDS.iter().map(|id| {
        let (model, source) = launch_model(cfg, id);
        let args = cfg
            .agent_binding(id)
            .map(|b| b.args.clone())
            .unwrap_or_default();
        let yolo = get(cfg, &Setting::Yolo(id.to_string())).as_deref() == Some("true");
        let mut row = json!({ "model": model, "model_source": source, "args": args, "yolo": yolo });
        if team::supports(id) {
            row["team"] = team::saved(cfg, id).to_json();
        }
        (id.to_string(), row)
    }));
    let profile = cfg
        .profiles
        .get(&cfg.active_profile)
        .cloned()
        .unwrap_or_default();
    json!({
        "agent": get(cfg, &Setting::DefaultAgent),
        "last_agent": cfg.last_tool,
        "mcp_auto": cfg.mcp_auto,
        "team": cfg.team.to_json(),
        "skills": cfg.skills,
        "agents": agents,
        "claude": {
            "haiku": profile.claude_haiku(),
            "sonnet": profile.claude_sonnet(),
            "opus": profile.claude_opus(),
            "fable": profile.claude_fable(),
        },
    })
}

/// Text rows for `anyr config`: agents with something set, plus the default.
pub(crate) fn launcher_rows(cfg: &Config) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    if let Some(agent) = get(cfg, &Setting::DefaultAgent) {
        rows.push(("launch".to_string(), agent));
    }
    for id in crate::agents::IDS {
        let (model, source) = launch_model(cfg, id);
        let args = get(cfg, &Setting::Args(id.to_string()));
        let yolo = get(cfg, &Setting::Yolo(id.to_string())).as_deref() == Some("true");
        if source != "agent" && args.is_none() && !yolo {
            continue;
        }
        let mut detail = crate::spawn::session_model_label(&model);
        if let Some(args) = args {
            detail.push_str(&format!("  ·  {args}"));
        }
        if yolo {
            detail.push_str("  ·  yolo");
        }
        rows.push((id.to_string(), detail));
    }
    rows
}

/// Why `config get` exits 1: a script reads the exit code, a person this line.
fn not_set_sentence(key: &str, setting: &Setting) -> String {
    match setting {
        Setting::Model(id) => format!("{key} is not set; {id} uses the shared default model."),
        Setting::Account(id) => format!("{key} is not set; {id} uses the active account."),
        _ => format!("{key} is not set."),
    }
}

/// `anyr config get <key>`, `set <key> <value>`, `unset <key>`.
pub(crate) fn run(
    verb: &str,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let bin_usage = match verb {
        "set" => "Usage: {bin} config set <key> <value>",
        _ => "Usage: {bin} config get|unset <key>",
    };
    let key = parsed
        .passthrough
        .get(1)
        .cloned()
        .ok_or_else(|| hint(bin_usage))?;
    let setting = parse_key(&key)?;
    let path = config_path(parsed, env);
    let json_out = parsed.flag_true("json");
    if verb == "get" {
        let cfg = load_config(&path)?.unwrap_or_default();
        let value = get(&cfg, &setting);
        if json_out {
            crate::cmd::view::print_json(&json!({ "key": key, "value": value }));
            return Ok(0);
        }
        return match value {
            Some(v) => {
                println!("{v}");
                Ok(0)
            }
            None => {
                #[cfg(feature = "native")]
                crate::counters::answered();
                Err(crate::exit::tag(
                    crate::exit::ERROR,
                    not_set_sentence(&key, &setting),
                ))
            }
        };
    }
    let value = match verb {
        "set" => {
            let rest = &parsed.passthrough[2..];
            if rest.is_empty() {
                return Err(hint(bin_usage));
            }
            Some(rest.join(" "))
        }
        _ => None,
    };
    let mut cfg = load_config(&path)?.unwrap_or_default();
    set(&mut cfg, &key, &setting, value.as_deref())?;
    crate::config::write_config(&cfg, &path)?;
    let stored = get(&cfg, &setting);
    if json_out {
        crate::cmd::view::print_json(&json!({ "key": key, "value": stored }));
    } else {
        match &stored {
            Some(v) => println!("{key} = {v}"),
            None => println!("{key} unset"),
        }
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::default()
    }

    #[test]
    fn every_setting_names_a_key_that_parses_back_to_it() {
        // WHY: the launcher prints `config set <key>` for each row it writes;
        // a key that parses to another setting would teach the wrong command.
        let mut all = vec![
            Setting::DefaultAgent,
            Setting::McpAuto,
            Setting::ShowUninstalled,
            Setting::UpdateAuto,
            Setting::UpdateChannel,
        ];
        all.push(Setting::Skills);
        for role in Role::ALL {
            all.extend([
                Setting::TeamRole(role),
                Setting::AgentRole("claude".into(), role),
            ]);
        }
        all.extend(TIERS.iter().map(|(_, t)| Setting::ClaudeTier(*t)));
        for id in crate::agents::IDS {
            let id = id.to_string();
            all.extend([
                Setting::Model(id.clone()),
                Setting::Args(id.clone()),
                Setting::Yolo(id.clone()),
                Setting::Account(id.clone()),
                Setting::Exacto(id.clone()),
                Setting::Tools(id.clone()),
                Setting::Context1m(id),
            ]);
        }
        for s in all {
            assert_eq!(parse_key(&s.key()), Ok(s.clone()), "{}", s.key());
        }
    }

    #[test]
    fn every_documented_key_parses_and_unknown_ones_are_usage_errors() {
        assert_eq!(parse_key("launcher.agent"), Ok(Setting::DefaultAgent));
        assert_eq!(
            parse_key("launcher.cc.model"),
            Ok(Setting::Model("claude".into()))
        );
        assert_eq!(
            parse_key("launcher.pi.args"),
            Ok(Setting::Args("pi".into()))
        );
        assert_eq!(
            parse_key("launcher.codex.yolo"),
            Ok(Setting::Yolo("codex".into()))
        );
        assert_eq!(
            parse_key("launcher.claude.opus"),
            Ok(Setting::ClaudeTier(Tier::Opus))
        );
        assert_eq!(
            parse_key("launcher.cc.account"),
            Ok(Setting::Account("claude".into()))
        );
        assert_eq!(
            parse_key("launcher.grok.exacto"),
            Ok(Setting::Exacto("grok".into()))
        );
        assert_eq!(
            parse_key("launcher.grok.tools"),
            Ok(Setting::Tools("grok".into()))
        );
        assert_eq!(
            parse_key("launcher.grok.context_1m"),
            Ok(Setting::Context1m("grok".into()))
        );
        assert_eq!(parse_key("launcher.mcp_auto"), Ok(Setting::McpAuto));
        assert_eq!(parse_key("update.channel"), Ok(Setting::UpdateChannel));
        for bad in [
            "launcher",
            "launcher.vim.model",
            "launcher.claude.colour",
            "launcher.team.main",
            // WHY: codex runs no team yet; saving a role would do nothing.
            "launcher.crush.think",
            "mcp.auto",
        ] {
            let err = parse_key(bad).unwrap_err();
            assert!(err.starts_with(crate::cmd::dispatch::USAGE), "{bad}: {err}");
        }
    }

    #[test]
    fn launcher_settings_land_in_the_existing_config_fields() {
        let mut c = cfg();
        let put = |c: &mut Config, k: &str, v: Option<&str>| {
            set(c, k, &parse_key(k).unwrap(), v).unwrap()
        };
        put(&mut c, "launcher.agent", Some("codex"));
        put(
            &mut c,
            "launcher.claude.model",
            Some("minimax/minimax-m3.1-flash"),
        );
        put(
            &mut c,
            "launcher.claude.args",
            Some("--verbose  --add-dir /tmp"),
        );
        put(&mut c, "launcher.codex.yolo", Some("on"));
        put(&mut c, "launcher.claude.haiku", Some("anyrouter/free"));
        put(&mut c, "launcher.mcp_auto", Some("off"));
        put(&mut c, "update.channel", Some("beta"));
        let p = &c.profiles["default"];
        assert_eq!(p.default_tool.as_deref(), Some("codex"));
        assert_eq!(p.claude_haiku.as_deref(), Some("anyrouter/free"));
        let claude = &c.agents["claude"];
        assert_eq!(
            claude.default_model.as_deref(),
            Some("minimax/minimax-m3.1-flash")
        );
        assert_eq!(claude.args, vec!["--verbose", "--add-dir", "/tmp"]);
        assert!(c.tools["codex"].extra_flag("yolo"));
        assert_eq!(
            (c.mcp_auto, c.channel.as_deref()),
            (Some(false), Some("beta"))
        );

        let yaml = crate::config::serialize_config(&c);
        let back = crate::config::parse_config(&yaml);
        assert_eq!(back.agents["claude"].args, claude.args, "{yaml}");
        assert_eq!(
            get(&back, &Setting::Yolo("codex".into())).as_deref(),
            Some("true")
        );
    }

    #[test]
    fn set_pins_auto_too_and_only_unset_clears() {
        let mut c = cfg();
        let key = "launcher.pi.model";
        set(&mut c, key, &parse_key(key).unwrap(), Some("a/b")).unwrap();
        assert_eq!(launch_model(&c, "pi"), ("a/b".to_string(), "agent"));
        // WHY: an agent must be able to pin auto while the shared default is
        // something else, so "set here" means set here.
        set(&mut c, key, &parse_key(key).unwrap(), Some("auto")).unwrap();
        assert_eq!(
            launch_model(&c, "pi"),
            ("anyrouter/auto".to_string(), "agent")
        );
        set(&mut c, key, &parse_key(key).unwrap(), None).unwrap();
        assert_eq!(launch_model(&c, "pi").1, "default");
        assert!(c.agents.is_empty(), "an empty binding is pruned");
        set(&mut c, "launcher.agent", &Setting::DefaultAgent, Some("pi")).unwrap();
        set(&mut c, "launcher.agent", &Setting::DefaultAgent, None).unwrap();
        assert_eq!(get(&c, &Setting::DefaultAgent), None);
    }

    #[test]
    fn bad_values_are_usage_errors_and_change_nothing() {
        let mut c = cfg();
        for (k, v) in [
            ("launcher.agent", "vim"),
            ("launcher.mcp_auto", "maybe"),
            ("update.channel", "nightly"),
        ] {
            let err = set(&mut c, k, &parse_key(k).unwrap(), Some(v)).unwrap_err();
            assert!(
                err.starts_with(crate::cmd::dispatch::USAGE),
                "{k}={v}: {err}"
            );
        }
        assert_eq!(c, cfg());
    }

    #[test]
    fn claude_tiers_belong_to_the_account_claude_launches_with() {
        // WHY: a launch reads the tier models from claude's bound account, but
        // the setting wrote them to the active one, so a tier set on screen
        // did nothing for the launch.
        let mut c = crate::config::parse_config(
            "active_profile: main\nprofiles:\n  main:\n    api_key: sk-ar-v1-main\n  work:\n    api_key: sk-ar-v1-work\n    claude_haiku: z/work-haiku\nagents:\n  claude:\n    profile: work\n",
        );
        let tier = Setting::ClaudeTier(Tier::Haiku);
        assert_eq!(tier_account(&c), "work");
        assert_eq!(get(&c, &tier).as_deref(), Some("z/work-haiku"));
        set(&mut c, &tier.key(), &tier, Some("z/new")).unwrap();
        assert_eq!(c.profiles["work"].claude_haiku.as_deref(), Some("z/new"));
        assert_eq!(c.profiles["main"].claude_haiku, None);
        // Unbound, or bound to an account that is gone: the active one.
        c.agent_binding_mut("claude").profile = Some("gone".into());
        assert_eq!(tier_account(&c), "main");
    }
}
