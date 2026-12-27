use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::spawn::{create_default_tools, ToolConfig};
use crate::team::Team;

pub const DEFAULT_BASE_URL: &str = "https://anyrouter.dev/api";
pub const DEFAULT_TIMEOUT_MS: i64 = 3_000_000;
pub const DEFAULT_PROFILE: &str = "default";
pub const DEFAULT_PRESET: &str = "@preset/coding-stack";
/// Documented gateway auto preset. Never invent a catalog SKU for this slot.
pub const DEFAULT_MODEL: &str = "anyrouter/auto";
/// Free-tier defaults: work for a brand-new account (no credits, no BYOK).
/// Switch with `--model` or `anyr models use`. Keep as string literals; the
/// anyrouter repo check parses them.
pub const DEFAULT_CLAUDE_HAIKU: &str = "anyrouter/free";
pub const DEFAULT_CLAUDE_SONNET: &str = "anyrouter/free";
pub const DEFAULT_CLAUDE_OPUS: &str = "anyrouter/free";
pub const DEFAULT_CLAUDE_FABLE: &str = "anyrouter/free";

#[derive(Debug, Clone, PartialEq)]
pub enum YamlValue {
    Map(BTreeMap<String, YamlValue>),
    String(String),
    Bool(bool),
    Int(i64),
    Null,
}

impl YamlValue {
    pub fn as_map(&self) -> Option<&BTreeMap<String, YamlValue>> {
        match self {
            YamlValue::Map(map) => Some(map),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            YamlValue::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_string_lossy(&self) -> String {
        match self {
            YamlValue::String(s) => s.clone(),
            YamlValue::Bool(b) => b.to_string(),
            YamlValue::Int(n) => n.to_string(),
            YamlValue::Null => String::new(),
            YamlValue::Map(_) => String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Profile {
    pub api_key: Option<String>,
    pub management_key: Option<String>,
    pub base_url: Option<String>,
    pub pinned_preset: Option<String>,
    pub default_model: Option<String>,
    pub default_tool: Option<String>,
    pub claude_haiku: Option<String>,
    pub claude_sonnet: Option<String>,
    pub claude_opus: Option<String>,
    pub claude_fable: Option<String>,
    pub timeout_ms: Option<i64>,
    /// rk_ pairing token for `anyr relay` (shared with the TS CLI).
    pub relay_token: Option<String>,
    /// Cached paired-device id so `relay --pool` can PATCH without a lookup.
    pub relay_device_id: Option<String>,
    /// Device name chosen once for `anyr relay`, so it stays stable.
    pub relay_device_name: Option<String>,
    pub extra: BTreeMap<String, YamlValue>,
}

impl Profile {
    pub fn base_url(&self) -> &str {
        self.base_url.as_deref().unwrap_or(DEFAULT_BASE_URL)
    }

    pub fn pinned_preset(&self) -> &str {
        self.pinned_preset.as_deref().unwrap_or(DEFAULT_PRESET)
    }

    pub fn default_model(&self) -> &str {
        self.default_model.as_deref().unwrap_or(DEFAULT_MODEL)
    }

    pub fn claude_haiku(&self) -> &str {
        nonempty(&self.claude_haiku).unwrap_or(DEFAULT_CLAUDE_HAIKU)
    }

    pub fn claude_sonnet(&self) -> &str {
        nonempty(&self.claude_sonnet).unwrap_or(DEFAULT_CLAUDE_SONNET)
    }

    pub fn claude_opus(&self) -> &str {
        nonempty(&self.claude_opus).unwrap_or(DEFAULT_CLAUDE_OPUS)
    }

    pub fn claude_fable(&self) -> &str {
        nonempty(&self.claude_fable).unwrap_or(DEFAULT_CLAUDE_FABLE)
    }

    pub fn timeout_ms(&self) -> i64 {
        self.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS)
    }
}

fn nonempty(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Per-coding-agent overrides. When set, launch uses these instead of the
/// session-wide active profile / default model. A stored `api_key` is used
/// as-is — launch must not silently fall back to the default profile key.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentBinding {
    pub profile: Option<String>,
    pub api_key: Option<String>,
    pub default_model: Option<String>,
    /// Reasoning effort the agent launches with when `--effort` is not given
    /// (`agents.<id>.effort`).
    pub effort: Option<String>,
    /// Flags passed to the agent on every launch, before the user's own
    /// (`agents.<id>.args`, space separated).
    pub args: Vec<String>,
    /// This agent's own team models (`agents.<id>.{think,code,fast}`), before
    /// the shared `team`.
    pub team: Team,
    /// Request-level routing controls. Field names match AnyRouter presets
    /// (`provider.sort`, `require_params`, `min_context`).
    pub routing: RoutingConstraints,
    /// Keys under `agents.<id>` this build does not read, kept so a rewrite
    /// does not drop what another CLI build wrote.
    pub extra: BTreeMap<String, YamlValue>,
    /// Same, for unread keys under `agents.<id>.provider`.
    pub provider_extra: BTreeMap<String, YamlValue>,
}

impl AgentBinding {
    /// True when the entry holds nothing at all, unread keys included. Only
    /// then may a writer drop it.
    fn is_unused(&self) -> bool {
        self.is_empty() && self.extra.is_empty() && self.provider_extra.is_empty()
    }

    pub fn is_empty(&self) -> bool {
        self.profile
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
            && self
                .api_key
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            && self
                .default_model
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            && self
                .effort
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .is_empty()
            && self.args.is_empty()
            && self.team.is_empty()
            && self.routing.is_empty()
    }
}

/// Routing filters forwarded on launch. Same names as AnyRouter preset /
/// chat-completion request fields (API issue sibling).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RoutingConstraints {
    /// `provider.sort` — `"exacto"` when the user wants Exacto quality routing.
    pub sort: Option<String>,
    /// `require_params` — e.g. `["tools"]` to require tool-calling backends.
    pub require_params: Vec<String>,
    /// `min_context` — e.g. `1_000_000` to require a ≥1M context window.
    pub min_context: Option<i64>,
}

pub const ROUTING_SORT_EXACTO: &str = "exacto";
pub const ROUTING_PARAM_TOOLS: &str = "tools";
pub const ROUTING_MIN_1M_CONTEXT: i64 = 1_000_000;

/// `[1m]` → 1_000_000, `[500k]` → 500_000. None if the id has no floor suffix.
pub fn parse_context_window_suffix(model: &str) -> Option<i64> {
    let s = model.trim();
    let start = s.rfind('[')?;
    if !s.ends_with(']') || start + 2 >= s.len() {
        return None;
    }
    let inner = &s[start + 1..s.len() - 1];
    if inner.len() < 2 {
        return None;
    }
    let (num, unit) = inner.split_at(inner.len() - 1);
    let n: i64 = num.parse().ok()?;
    if n <= 0 {
        return None;
    }
    match unit {
        "k" | "K" => Some(n.saturating_mul(1_000)),
        "m" | "M" => Some(n.saturating_mul(1_000_000)),
        _ => None,
    }
}

/// Catalog id without a `[<n>k|m]` floor suffix.
pub fn strip_context_window_suffix(model: &str) -> &str {
    let s = model.trim();
    if parse_context_window_suffix(s).is_some() {
        if let Some(i) = s.rfind('[') {
            return s[..i].trim_end();
        }
    }
    s
}

impl RoutingConstraints {
    pub fn is_empty(&self) -> bool {
        self.sort.as_deref().map(str::trim).unwrap_or("").is_empty()
            && self.require_params.is_empty()
            && self.min_context.is_none()
    }

    pub fn wants_exacto(&self) -> bool {
        self.sort
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| s.eq_ignore_ascii_case(ROUTING_SORT_EXACTO))
    }

    pub fn requires_tools(&self) -> bool {
        self.require_params
            .iter()
            .any(|p| p.trim().eq_ignore_ascii_case(ROUTING_PARAM_TOOLS))
    }

    pub fn requires_1m_context(&self) -> bool {
        self.min_context
            .is_some_and(|n| n >= ROUTING_MIN_1M_CONTEXT)
    }

    pub fn set_exacto(&mut self, on: bool) {
        self.sort = on.then(|| ROUTING_SORT_EXACTO.to_string());
    }

    pub fn set_require_tools(&mut self, on: bool) {
        self.require_params
            .retain(|p| !p.trim().eq_ignore_ascii_case(ROUTING_PARAM_TOOLS));
        if on {
            self.require_params.push(ROUTING_PARAM_TOOLS.to_string());
        }
    }

    pub fn set_require_1m(&mut self, on: bool) {
        self.min_context = on.then_some(ROUTING_MIN_1M_CONTEXT);
    }

    /// Raise the token floor. Higher (stricter) wins.
    pub fn merge_min_context(&mut self, floor: i64) {
        if floor <= 0 {
            return;
        }
        self.min_context = Some(match self.min_context {
            Some(existing) => existing.max(floor),
            None => floor,
        });
    }

    /// Merge `[1m]` / `[500k]` on a model id into `min_context` (higher wins).
    pub fn apply_model_id_context_suffix(&mut self, model: &str) {
        if let Some(n) = parse_context_window_suffix(model) {
            self.merge_min_context(n);
        }
    }

    /// JSON object merged into the inference request body (Claude
    /// `CLAUDE_CODE_EXTRA_BODY`, printed on dry-run for every agent).
    pub fn extra_body_json(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut body = serde_json::Map::new();
        let mut provider = serde_json::Map::new();
        if let Some(sort) = self
            .sort
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            provider.insert("sort".into(), serde_json::json!(sort));
        }
        if let Some(n) = self.min_context {
            provider.insert("min_context".into(), serde_json::json!(n));
        }
        if !provider.is_empty() {
            body.insert("provider".into(), serde_json::Value::Object(provider));
        }
        if !self.require_params.is_empty() {
            let params: Vec<&str> = self
                .require_params
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !params.is_empty() {
                body.insert("require_params".into(), serde_json::json!(params));
            }
        }
        if body.is_empty() {
            return None;
        }
        Some(serde_json::Value::Object(body).to_string())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub active_profile: String,
    pub last_tool: Option<String>,
    /// `None` means default on. Explicit `false` disables background auto-update.
    pub auto_update: Option<bool>,
    /// `None` means default on. Explicit `false` stops the anonymous install ping.
    pub telemetry: Option<bool>,
    /// Optional OpenTelemetry (OTLP/HTTP) endpoint for telemetry pings.
    /// Written by the installer via `ANYR_TELEMETRY_OTLP_ENDPOINT` at install
    /// time. When set, telemetry is sent as OTLP/HTTP/JSON metrics instead of PostHog.
    pub telemetry_endpoint: Option<String>,
    /// Upgrade channel: `stable` (default) or `beta`. Not shown in `ar config`.
    pub channel: Option<String>,
    /// `mcp.auto`: `None` follows the workspace setting; `false` never wires the
    /// AnyRouter MCP gateway into a launched agent on this machine.
    pub mcp_auto: Option<bool>,
    /// `show_uninstalled`: Home lists the agents that are not installed too.
    /// `None` hides them behind one row.
    pub show_uninstalled: Option<bool>,
    /// `team.{think,code,fast}`: the models every agent's team runs on.
    pub team: Team,
    /// `skills`: a local plugin directory to load into Claude Code, or `off`.
    pub skills: Option<String>,
    /// Top-level keys this build does not read (the TypeScript CLI or a newer
    /// build may write them). They round-trip through every write.
    pub extra: BTreeMap<String, YamlValue>,
    /// Unread keys under `update:`, `mcp:` and `team:`, kept for the same reason.
    pub update_extra: BTreeMap<String, YamlValue>,
    pub mcp_extra: BTreeMap<String, YamlValue>,
    pub team_extra: BTreeMap<String, YamlValue>,
    pub profiles: BTreeMap<String, Profile>,
    /// Per-agent model / account / key. Keys are canonical tool ids (`claude`, …).
    pub agents: BTreeMap<String, AgentBinding>,
    pub tools: BTreeMap<String, ToolConfig>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            active_profile: DEFAULT_PROFILE.into(),
            last_tool: None,
            auto_update: None,
            telemetry: None,
            telemetry_endpoint: None,
            channel: None,
            mcp_auto: None,
            show_uninstalled: None,
            team: Team::default(),
            skills: None,
            extra: BTreeMap::new(),
            update_extra: BTreeMap::new(),
            mcp_extra: BTreeMap::new(),
            team_extra: BTreeMap::new(),
            profiles: BTreeMap::new(),
            agents: BTreeMap::new(),
            tools: create_default_tools(),
        }
    }
}

impl Config {
    pub fn auto_update(&self) -> bool {
        self.auto_update.unwrap_or(true)
    }

    pub fn channel(&self) -> &str {
        match self
            .channel
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(ch) => ch,
            None => "stable",
        }
    }

    pub fn agent_binding(&self, tool: &str) -> Option<&AgentBinding> {
        let id = crate::spawn::canonical_tool(tool);
        self.agents.get(id).or_else(|| self.agents.get(tool))
    }

    pub fn agent_binding_mut(&mut self, tool: &str) -> &mut AgentBinding {
        let id = crate::spawn::canonical_tool(tool).to_string();
        self.agents.entry(id).or_default()
    }

    /// The agent a bare launch starts: `--tool`, then `launcher.agent`
    /// (`default_tool`), then the last one launched. A saved id that is not
    /// an agent anyr launches (a leftover from another CLI) is no preference.
    pub fn preferred_agent(&self, flag: Option<&str>) -> Option<String> {
        let pinned = self
            .profiles
            .get(&self.active_profile)
            .and_then(|p| p.default_tool.as_deref());
        let saved = [pinned, self.last_tool.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .find(|s| crate::agents::agent(s).is_some());
        [flag.map(str::trim).filter(|s| !s.is_empty()), saved]
            .into_iter()
            .flatten()
            .next()
            .map(str::to_string)
    }

    pub fn prune_empty_agents(&mut self) {
        self.agents.retain(|_, b| !b.is_unused());
    }

    /// Point every agent bound to account `old` at `new`, or unbind it when
    /// `new` is `None`. Returns the agents it changed.
    pub fn rebind_agents(&mut self, old: &str, new: Option<&str>) -> Vec<String> {
        let mut changed = Vec::new();
        for (id, binding) in &mut self.agents {
            if binding.profile.as_deref().map(str::trim) == Some(old) {
                binding.profile = new.map(str::to_string);
                changed.push(id.clone());
            }
        }
        self.prune_empty_agents();
        changed
    }
}

pub struct DefaultProfileInput {
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub preset: Option<String>,
    pub timeout_ms: Option<i64>,
    pub default_model: Option<String>,
}

pub fn normalize_preset(input: &str) -> String {
    let value = input.trim();
    if let Some(rest) = value.strip_prefix("@presets/") {
        return format!("@preset/{rest}");
    }
    if value.starts_with("@preset/") {
        return value.to_string();
    }
    if !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return format!("@preset/{value}");
    }
    value.to_string()
}

pub fn create_default_profile(input: DefaultProfileInput) -> Profile {
    Profile {
        api_key: input.api_key,
        base_url: Some(input.base_url.unwrap_or_else(|| DEFAULT_BASE_URL.into())),
        pinned_preset: Some(normalize_preset(
            input.preset.as_deref().unwrap_or(DEFAULT_PRESET),
        )),
        default_model: Some(input.default_model.unwrap_or_else(|| DEFAULT_MODEL.into())),
        timeout_ms: Some(input.timeout_ms.unwrap_or(DEFAULT_TIMEOUT_MS)),
        ..Profile::default()
    }
}

/// The user's home. PowerShell and cmd set no HOME, and the config, with the
/// API key in it, must not land in the current folder.
fn home_dir() -> Option<PathBuf> {
    let home = std::env::var_os("HOME");
    #[cfg(windows)]
    let home = home.or_else(|| std::env::var_os("USERPROFILE"));
    home.map(PathBuf::from)
}

pub fn resolve_config_path(flag: Option<&str>, env: &BTreeMap<String, String>) -> PathBuf {
    if let Some(p) = flag.filter(|s| !s.is_empty()) {
        return PathBuf::from(p);
    }
    if let Some(home) = env
        .get("ANYROUTER_HOME")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return PathBuf::from(home).join("config.yaml");
    }
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".anyrouter")
        .join("config.yaml")
}

pub fn get_active_profile<'a>(
    config: &'a Config,
    profile_name: Option<&str>,
    env: &BTreeMap<String, String>,
) -> Result<&'a Profile, String> {
    let env_name = env
        .get("ANYROUTER_PROFILE")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty());
    let name = profile_name
        .filter(|s| !s.is_empty())
        .or(env_name)
        .unwrap_or(config.active_profile.as_str());
    config
        .profiles
        .get(name)
        .ok_or_else(|| format!("Profile \"{name}\" was not found in AnyRouter config."))
}

pub fn upsert_profile(mut config: Config, name: &str, profile: Profile) -> Config {
    config.profiles.insert(name.to_string(), profile);
    if config.active_profile.is_empty() {
        config.active_profile = name.to_string();
    }
    config
}

pub fn set_active_profile(mut config: Config, name: &str) -> Result<Config, String> {
    if !config.profiles.contains_key(name) {
        let existing = config
            .profiles
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "Account \"{name}\" was not found. Existing: {}.",
            if existing.is_empty() {
                "(none)".into()
            } else {
                existing
            }
        ));
    }
    config.active_profile = name.to_string();
    Ok(config)
}

pub fn valid_account_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

fn parse_yaml_scalar(raw: &str) -> YamlValue {
    match raw {
        "true" => YamlValue::Bool(true),
        "false" => YamlValue::Bool(false),
        "null" => YamlValue::Null,
        _ if raw.chars().all(|c| c.is_ascii_digit() || c == '-') && raw.parse::<i64>().is_ok() => {
            YamlValue::Int(raw.parse().unwrap())
        }
        _ if raw.starts_with('"') => serde_json::from_str::<String>(raw)
            .map(YamlValue::String)
            .unwrap_or_else(|_| YamlValue::String(raw.trim_matches('"').into())),
        _ => YamlValue::String(raw.to_string()),
    }
}

fn yaml_scalar(value: &str) -> String {
    // A string the reader would take for another type (`"1"`, `"true"`) is
    // quoted so it reads back as the string it is.
    if value.is_empty()
        || parse_yaml_scalar(value) != YamlValue::String(value.to_string())
        || value.contains(|c: char| c.is_control() || matches!(c, ':' | '#' | '@'))
        || value.starts_with(' ')
        || value.ends_with(' ')
    {
        return serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""));
    }
    value.to_string()
}

pub fn yaml_scalar_value(value: &YamlValue) -> String {
    match value {
        YamlValue::Bool(b) => b.to_string(),
        YamlValue::Int(n) => n.to_string(),
        YamlValue::Null => "null".into(),
        YamlValue::String(s) => yaml_scalar(s),
        YamlValue::Map(_) => String::new(),
    }
}

/// `key: value` for an entry the reader kept but this build does not own,
/// nested maps included, indented by `indent` spaces.
pub fn yaml_entry_lines(key: &str, value: &YamlValue, indent: usize) -> Vec<String> {
    let pad = " ".repeat(indent);
    match value {
        YamlValue::Map(map) => {
            let mut lines = vec![format!("{pad}{key}:")];
            lines.extend(yaml_map_lines(map, indent + 2));
            lines
        }
        _ => vec![format!("{pad}{key}: {}", yaml_scalar_value(value))],
    }
}

fn yaml_map_lines(map: &BTreeMap<String, YamlValue>, indent: usize) -> Vec<String> {
    map.iter()
        .flat_map(|(k, v)| yaml_entry_lines(k, v, indent))
        .collect()
}

fn map_at_path<'a>(
    root: &'a mut BTreeMap<String, YamlValue>,
    path: &[String],
) -> &'a mut BTreeMap<String, YamlValue> {
    let mut cur = root;
    for key in path {
        cur = match cur.get_mut(key) {
            Some(YamlValue::Map(m)) => m,
            _ => panic!("yaml path missing {key}"),
        };
    }
    cur
}

/// Top-level keys that hold a map. `profiles`, `agents` and `tools` hold one
/// map per account, agent or tool.
const SECTIONS: [&str; 5] = ["profiles", "agents", "tools", "update", "mcp"];
const ENTRY_SECTIONS: [&str; 3] = ["profiles", "agents", "tools"];

/// The tree the reader builds, and the first line it could not read. The tree
/// is best effort: a bad line is skipped, never a reason to stop.
fn scan_yaml(source: &str) -> (BTreeMap<String, YamlValue>, Option<String>) {
    let mut root = BTreeMap::new();
    let mut stack: Vec<(isize, Vec<String>)> = vec![(-1, vec![])];
    let mut problem: Option<String> = None;

    for (i, raw_line) in source.split('\n').enumerate() {
        let n = i + 1;
        let raw_line = raw_line.trim_end_matches('\r');
        if raw_line.trim().is_empty() || raw_line.trim().starts_with('#') {
            continue;
        }
        let indent = raw_line.len() - raw_line.trim_start().len();
        let line = raw_line.trim();
        // The lines are never echoed: a value may be a key.
        let Some(colon) = line.find(':') else {
            problem.get_or_insert(format!("line {n} is not \"key: value\""));
            continue;
        };
        let key = line[..colon].trim().to_string();
        let raw_value = line[colon + 1..].trim();

        while stack.len() > 1 && indent as isize <= stack.last().unwrap().0 {
            stack.pop();
        }
        let parent_path = stack.last().unwrap().1.clone();
        if !raw_value.is_empty() && raw_value != "{}" {
            let section = match parent_path.as_slice() {
                [] if SECTIONS.contains(&key.as_str()) => Some(key.as_str()),
                [s] if ENTRY_SECTIONS.contains(&s.as_str()) => Some(s.as_str()),
                _ => None,
            };
            if let Some(section) = section {
                problem.get_or_insert(format!(
                    "line {n}: \"{key}\" must be a map, with its entries indented below it (in \"{section}\")"
                ));
            }
        }
        if raw_value.starts_with('"') && !raw_value[1..].contains('"') {
            problem.get_or_insert(format!(
                "line {n}: the quote after \"{key}:\" is not closed"
            ));
        }
        let parent = map_at_path(&mut root, &parent_path);
        // The second one would replace the first, and with it every entry
        // the first held.
        if parent.contains_key(&key) {
            problem.get_or_insert(format!("line {n}: \"{key}\" appears twice"));
        }

        if raw_value.is_empty() {
            parent.insert(key.clone(), YamlValue::Map(BTreeMap::new()));
            let mut child_path = parent_path;
            child_path.push(key);
            stack.push((indent as isize, child_path));
        } else {
            parent.insert(key, parse_yaml_scalar(raw_value));
        }
    }
    (root, problem)
}

fn parse_yaml_map(source: &str) -> BTreeMap<String, YamlValue> {
    scan_yaml(source).0
}

/// Why `source` is not a config file, if it is not. The reader skips what it
/// cannot read, so a file that fails here would load as a smaller config, and
/// the next write would drop the rest.
pub fn check_config(source: &str) -> Result<(), String> {
    scan_yaml(source).1.map_or(Ok(()), Err)
}

fn profile_from_map(map: &BTreeMap<String, YamlValue>) -> Profile {
    let mut p = Profile::default();
    for (k, v) in map {
        match k.as_str() {
            "api_key" => p.api_key = Some(v.as_string_lossy()).filter(|s| !s.is_empty()),
            "management_key" => {
                p.management_key = Some(v.as_string_lossy()).filter(|s| !s.is_empty())
            }
            "base_url" => p.base_url = Some(v.as_string_lossy()),
            "pinned_preset" => p.pinned_preset = Some(normalize_preset(&v.as_string_lossy())),
            "default_model" => p.default_model = Some(v.as_string_lossy()),
            "default_tool" => p.default_tool = Some(v.as_string_lossy()).filter(|s| !s.is_empty()),
            "claude_haiku" => p.claude_haiku = Some(v.as_string_lossy()).filter(|s| !s.is_empty()),
            "claude_sonnet" => {
                p.claude_sonnet = Some(v.as_string_lossy()).filter(|s| !s.is_empty())
            }
            "claude_opus" => p.claude_opus = Some(v.as_string_lossy()).filter(|s| !s.is_empty()),
            "claude_fable" => p.claude_fable = Some(v.as_string_lossy()).filter(|s| !s.is_empty()),
            "timeout_ms" => {
                p.timeout_ms = match v {
                    YamlValue::Int(n) => Some(*n),
                    _ => v.as_string_lossy().parse().ok(),
                }
            }
            "relay_token" => p.relay_token = Some(v.as_string_lossy()).filter(|s| !s.is_empty()),
            "relay_device_id" => {
                p.relay_device_id = Some(v.as_string_lossy()).filter(|s| !s.is_empty())
            }
            "relay_device_name" => {
                p.relay_device_name = Some(v.as_string_lossy()).filter(|s| !s.is_empty())
            }
            _ => {
                p.extra.insert(k.clone(), v.clone());
            }
        }
    }
    p
}

fn agent_binding_from_map(map: &BTreeMap<String, YamlValue>) -> AgentBinding {
    let mut b = AgentBinding::default();
    for (k, v) in map {
        match k.as_str() {
            "profile" => b.profile = Some(v.as_string_lossy()).filter(|s| !s.is_empty()),
            "api_key" => b.api_key = Some(v.as_string_lossy()).filter(|s| !s.is_empty()),
            "default_model" => {
                b.default_model = Some(v.as_string_lossy()).filter(|s| !s.is_empty())
            }
            "effort" => b.effort = Some(v.as_string_lossy()).filter(|s| !s.trim().is_empty()),
            "provider" => {
                if let Some(pm) = v.as_map() {
                    b.provider_extra = unread(pm, &["sort"]);
                    if let Some(sort) = pm
                        .get("sort")
                        .map(|s| s.as_string_lossy())
                        .filter(|s| !s.trim().is_empty())
                    {
                        b.routing.sort = Some(sort);
                    }
                }
            }
            "sort" => {
                let s = v.as_string_lossy();
                if !s.trim().is_empty() {
                    b.routing.sort = Some(s);
                }
            }
            "require_params" => b.routing.require_params = parse_require_params(v),
            "args" => b.args = split_args(&v.as_string_lossy()),
            "min_context" => {
                b.routing.min_context = match v {
                    YamlValue::Int(n) => Some(*n),
                    YamlValue::Bool(true) => Some(ROUTING_MIN_1M_CONTEXT),
                    _ => v.as_string_lossy().parse().ok(),
                }
            }
            _ if b.team.read(k, v) => {}
            _ => {
                b.extra.insert(k.clone(), v.clone());
            }
        }
    }
    b
}

/// `agents.<id>.args`: flags split on whitespace. Quoting is not supported;
/// an argument with spaces goes after `--` on the command line instead.
pub fn split_args(raw: &str) -> Vec<String> {
    raw.split_whitespace().map(str::to_string).collect()
}

fn parse_require_params(value: &YamlValue) -> Vec<String> {
    match value {
        YamlValue::Bool(true) => vec![ROUTING_PARAM_TOOLS.to_string()],
        YamlValue::Bool(false) | YamlValue::Null => Vec::new(),
        YamlValue::Map(map) => map
            .values()
            .map(|v| v.as_string_lossy())
            .filter(|s| !s.trim().is_empty())
            .collect(),
        YamlValue::Int(_) | YamlValue::String(_) => value
            .as_string_lossy()
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
    }
}

fn yaml_bool(v: &YamlValue) -> Option<bool> {
    match v {
        YamlValue::Bool(b) => Some(*b),
        YamlValue::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "on" | "yes" => Some(true),
            "false" | "0" | "off" | "no" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Every key `parse_config` reads at the top level, aliases included.
const ROOT_KEYS: &[&str] = &[
    "active_profile",
    "last_tool",
    "update",
    "auto_update",
    "telemetry",
    "telemetry_endpoint",
    "mcp",
    "show_uninstalled",
    "team",
    "skills",
    "channel",
    "update_channel",
    "profiles",
    "agents",
    "tools",
];

/// The entries of `map` whose key is not in `read`.
fn unread(map: &BTreeMap<String, YamlValue>, read: &[&str]) -> BTreeMap<String, YamlValue> {
    crate::sort::map(
        map.iter()
            .filter(|(k, _)| !read.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone())),
    )
}

pub fn parse_config(source: &str) -> Config {
    let root = parse_yaml_map(source);
    let mut config = Config::default();
    if let Some(s) = root.get("active_profile").and_then(|v| v.as_str()) {
        config.active_profile = s.to_string();
    }
    if let Some(s) = root.get("last_tool").and_then(|v| v.as_str()) {
        config.last_tool = Some(s.to_string());
    }
    // `update: { auto: false }`; the flat `auto_update:` older builds wrote
    // still reads.
    let nested = root
        .get("update")
        .and_then(|v| v.as_map())
        .and_then(|m| m.get("auto"));
    if let Some(v) = nested.or_else(|| root.get("auto_update")) {
        config.auto_update = yaml_bool(v);
    }
    if let Some(v) = root.get("telemetry") {
        config.telemetry = yaml_bool(v);
    }
    if let Some(v) = root.get("telemetry_endpoint").and_then(|v| v.as_str()) {
        config.telemetry_endpoint = Some(v.to_string());
    }
    if let Some(map) = root.get("mcp").and_then(|v| v.as_map()) {
        if let Some(v) = map.get("auto") {
            config.mcp_auto = yaml_bool(v);
        }
        config.mcp_extra = unread(map, &["auto"]);
    }
    if let Some(map) = root.get("update").and_then(|v| v.as_map()) {
        config.update_extra = unread(map, &["auto"]);
    }
    config.extra = unread(&root, ROOT_KEYS);
    if let Some(v) = root.get("show_uninstalled") {
        config.show_uninstalled = yaml_bool(v);
    }
    if let Some(map) = root.get("team").and_then(|v| v.as_map()) {
        for (k, v) in map {
            if !config.team.read(k, v) {
                config.team_extra.insert(k.clone(), v.clone());
            }
        }
    }
    config.skills = match root.get("skills") {
        Some(YamlValue::Bool(false)) => Some("off".into()),
        Some(v) => Some(v.as_string_lossy()).filter(|s| !s.is_empty()),
        None => None,
    };
    if let Some(s) = root
        .get("channel")
        .or_else(|| root.get("update_channel"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        config.channel = Some(s.to_ascii_lowercase());
    }
    if let Some(map) = root.get("profiles").and_then(|v| v.as_map()) {
        for (name, value) in map {
            if let Some(pm) = value.as_map() {
                config.profiles.insert(name.clone(), profile_from_map(pm));
            }
        }
    }
    if let Some(map) = root.get("agents").and_then(|v| v.as_map()) {
        for (name, value) in map {
            if let Some(am) = value.as_map() {
                let id = crate::spawn::canonical_tool(name).to_string();
                let binding = agent_binding_from_map(am);
                if !binding.is_unused() {
                    config.agents.insert(id, binding);
                }
            }
        }
    }
    if let Some(map) = root.get("tools").and_then(|v| v.as_map()) {
        for (name, value) in map {
            if let Some(tm) = value.as_map() {
                let mut tool = config
                    .tools
                    .get(name)
                    .cloned()
                    .unwrap_or_else(ToolConfig::default);
                tool.apply_yaml(tm);
                config.tools.insert(name.clone(), tool);
            }
        }
    }
    config
}

pub fn serialize_config(config: &Config) -> String {
    let mut lines = vec![format!(
        "active_profile: {}",
        yaml_scalar(&config.active_profile)
    )];
    if let Some(tool) = &config.last_tool {
        lines.push(format!("last_tool: {}", yaml_scalar(tool)));
    }
    if config.auto_update.is_some() || !config.update_extra.is_empty() {
        lines.push("update:".into());
        if let Some(v) = config.auto_update {
            lines.push(format!("  auto: {v}"));
        }
        lines.extend(yaml_map_lines(&config.update_extra, 2));
    }
    if let Some(v) = config.telemetry {
        lines.push(format!("telemetry: {v}"));
    }
    if let Some(ep) = &config.telemetry_endpoint {
        lines.push(format!("telemetry_endpoint: {}", yaml_scalar(ep)));
    }
    if let Some(ch) = &config.channel {
        lines.push(format!("channel: {}", yaml_scalar(ch)));
    }
    if config.mcp_auto.is_some() || !config.mcp_extra.is_empty() {
        lines.push("mcp:".into());
        if let Some(v) = config.mcp_auto {
            lines.push(format!("  auto: {v}"));
        }
        lines.extend(yaml_map_lines(&config.mcp_extra, 2));
    }
    if let Some(v) = config.show_uninstalled {
        lines.push(format!("show_uninstalled: {v}"));
    }
    if !config.team.is_empty() || !config.team_extra.is_empty() {
        lines.push("team:".into());
        for (role, id) in config.team.members() {
            lines.push(format!("  {}: {}", role.name(), yaml_scalar(id)));
        }
        lines.extend(yaml_map_lines(&config.team_extra, 2));
    }
    if let Some(skills) = &config.skills {
        lines.push(format!("skills: {}", yaml_scalar(skills)));
    }
    lines.push("profiles:".into());
    for (name, profile) in &config.profiles {
        lines.push(format!("  {name}:"));
        if let Some(k) = &profile.api_key {
            lines.push(format!("    api_key: {}", yaml_scalar(k)));
        }
        if let Some(k) = &profile.management_key {
            lines.push(format!("    management_key: {}", yaml_scalar(k)));
        }
        if let Some(u) = &profile.base_url {
            lines.push(format!("    base_url: {}", yaml_scalar(u)));
        }
        if let Some(p) = &profile.pinned_preset {
            lines.push(format!("    pinned_preset: {}", yaml_scalar(p)));
        }
        if let Some(m) = &profile.default_model {
            lines.push(format!("    default_model: {}", yaml_scalar(m)));
        }
        if let Some(t) = &profile.default_tool {
            lines.push(format!("    default_tool: {}", yaml_scalar(t)));
        }
        if let Some(m) = &profile.claude_haiku {
            lines.push(format!("    claude_haiku: {}", yaml_scalar(m)));
        }
        if let Some(m) = &profile.claude_sonnet {
            lines.push(format!("    claude_sonnet: {}", yaml_scalar(m)));
        }
        if let Some(m) = &profile.claude_opus {
            lines.push(format!("    claude_opus: {}", yaml_scalar(m)));
        }
        if let Some(m) = &profile.claude_fable {
            lines.push(format!("    claude_fable: {}", yaml_scalar(m)));
        }
        if let Some(t) = profile.timeout_ms {
            lines.push(format!("    timeout_ms: {t}"));
        }
        if let Some(k) = &profile.relay_token {
            lines.push(format!("    relay_token: {}", yaml_scalar(k)));
        }
        if let Some(id) = &profile.relay_device_id {
            lines.push(format!("    relay_device_id: {}", yaml_scalar(id)));
        }
        if let Some(n) = &profile.relay_device_name {
            lines.push(format!("    relay_device_name: {}", yaml_scalar(n)));
        }
        // Unknown/forward-compat fields (e.g. written by other CLI builds)
        // round-trip instead of being silently dropped on rewrite.
        lines.extend(yaml_map_lines(&profile.extra, 4));
    }
    let agents: Vec<(&String, &AgentBinding)> = config
        .agents
        .iter()
        .filter(|(_, b)| !b.is_unused())
        .collect();
    if !agents.is_empty() {
        lines.push("agents:".into());
        for (name, binding) in agents {
            lines.push(format!("  {name}:"));
            if let Some(p) = &binding.profile {
                lines.push(format!("    profile: {}", yaml_scalar(p)));
            }
            if let Some(k) = &binding.api_key {
                lines.push(format!("    api_key: {}", yaml_scalar(k)));
            }
            if let Some(m) = &binding.default_model {
                lines.push(format!("    default_model: {}", yaml_scalar(m)));
            }
            if let Some(e) = &binding.effort {
                lines.push(format!("    effort: {}", yaml_scalar(e)));
            }
            if !binding.args.is_empty() {
                // Always quoted: a leading `-` must not read as a YAML list item.
                let joined = binding.args.join(" ");
                lines.push(format!(
                    "    args: {}",
                    serde_json::to_string(&joined).unwrap_or_default()
                ));
            }
            for (role, id) in binding.team.members() {
                lines.push(format!("    {}: {}", role.name(), yaml_scalar(id)));
            }
            let sort = binding
                .routing
                .sort
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            if sort.is_some() || !binding.provider_extra.is_empty() {
                lines.push("    provider:".into());
                if let Some(sort) = sort {
                    lines.push(format!("      sort: {}", yaml_scalar(sort)));
                }
                lines.extend(yaml_map_lines(&binding.provider_extra, 6));
            }
            if !binding.routing.require_params.is_empty() {
                lines.push(format!(
                    "    require_params: {}",
                    yaml_scalar(&binding.routing.require_params.join(","))
                ));
            }
            if let Some(n) = binding.routing.min_context {
                lines.push(format!("    min_context: {n}"));
            }
            lines.extend(yaml_map_lines(&binding.extra, 4));
        }
    }
    let tools: Vec<(&String, Vec<String>)> = config
        .tools
        .iter()
        .map(|(name, tool)| {
            let base = crate::spawn::builtin(name).unwrap_or_default();
            (name, tool.to_yaml_lines(&base))
        })
        .filter(|(_, changed)| !changed.is_empty())
        .collect();
    if !tools.is_empty() {
        lines.push("tools:".into());
        for (name, changed) in tools {
            lines.push(format!("  {name}:"));
            lines.extend(changed);
        }
    }
    lines.extend(yaml_map_lines(&config.extra, 0));
    format!("{}\n", lines.join("\n"))
}

/// A config file that is there but cannot be used.
#[derive(Debug)]
pub struct ConfigError {
    pub path: PathBuf,
    /// What is wrong, without the path.
    pub detail: String,
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: {}. Fix it with: {} config edit",
            self.path.display(),
            self.detail,
            crate::help::invoked_bin()
        )
    }
}

impl From<ConfigError> for String {
    fn from(e: ConfigError) -> String {
        e.to_string()
    }
}

/// The text of the config file: None when there is no file yet.
fn read_source(path: &Path) -> Result<Option<String>, ConfigError> {
    let fail = |detail: String| ConfigError {
        path: path.to_path_buf(),
        detail,
    };
    match fs::read_to_string(path) {
        Ok(src) => check_config(&src).map(|()| Some(src)).map_err(fail),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(fail(e.to_string())),
    }
}

/// The config file: None when there is no file yet, an error when there is
/// one that cannot be read. An empty config is never the answer to a broken
/// file, because the next write would replace it.
pub fn load_config(path: &Path) -> Result<Option<Config>, ConfigError> {
    Ok(read_source(path)?.map(|src| parse_config(&src)))
}

pub fn read_config(path: &Path) -> Result<Config, String> {
    load_config(path)?.ok_or_else(|| {
        format!(
            "Missing AnyRouter config. Run: {} login (first run sets you up).",
            crate::help::invoked_bin()
        )
    })
}

/// Create `dir` (and parents) and make it owner-only (0700) on unix.
pub(crate) fn ensure_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Open `path` for writing, created owner-only (0600) on unix so the file is
/// never readable by others, not even briefly. `exclusive` fails if it exists.
pub(crate) fn open_private(path: &Path, exclusive: bool) -> std::io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true);
    if exclusive {
        opts.create_new(true);
    } else {
        opts.create(true).truncate(true);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// Write `body` to `path` as an owner-only file, fixing up a looser existing mode.
pub(crate) fn write_private(path: &Path, body: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut file = open_private(path, false)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(body)
}

/// Whether a config's text has a comment line, which a save does not keep.
fn has_comments(src: &str) -> bool {
    src.lines().any(|l| l.trim_start().starts_with('#'))
}

static COMMENTS_TOLD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static COMMENTS_HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static COMMENTS_PENDING: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// Keep the comment warning for `take_comment_notice` instead of printing it:
/// a full-screen launcher cannot print mid-session.
pub fn hold_comment_notice() {
    COMMENTS_HELD.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// The held comment warning, once.
pub fn take_comment_notice() -> Option<String> {
    COMMENTS_PENDING.lock().ok()?.take()
}

/// Say once per run that a save drops the comments in `path`.
fn warn_comments_dropped(path: &Path) {
    use std::sync::atomic::Ordering::SeqCst;
    if COMMENTS_TOLD.swap(true, SeqCst) {
        return;
    }
    let name = path
        .file_name()
        .map_or("config.yaml".into(), |n| n.to_string_lossy());
    let note = format!("Comments in {name} are not kept on save.");
    if COMMENTS_HELD.load(SeqCst) {
        if let Ok(mut slot) = COMMENTS_PENDING.lock() {
            *slot = Some(note);
        }
    } else {
        eprintln!("{note}");
    }
}

pub fn write_config(config: &Config, path: &Path) -> Result<(), String> {
    // Every writer starts from a config it loaded. When that load could not
    // read the file, what it holds is not the file, so never replace it.
    if read_source(path)?.is_some_and(|src| has_comments(&src)) {
        warn_comments_dropped(path);
    }
    if let Some(dir) = path.parent() {
        ensure_private_dir(dir).map_err(|e| format!("could not secure config dir: {e}"))?;
    }
    let body = serialize_config(config);
    let tmp = path.with_extension("yaml.tmp");
    // A stale tmp from a crashed run could carry a looser mode; start clean.
    let _ = fs::remove_file(&tmp);
    let written = open_private(&tmp, true).and_then(|mut f| {
        use std::io::Write;
        f.write_all(body.as_bytes())
    });
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Could not write config: {e}"));
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Could not replace config: {e}")
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn honors_anyrouter_home() {
        let mut env = BTreeMap::new();
        env.insert("ANYROUTER_HOME".into(), "/tmp/xyz".into());
        assert_eq!(
            resolve_config_path(None, &env),
            PathBuf::from("/tmp/xyz/config.yaml")
        );
    }

    #[test]
    fn parse_config_roundtrip_minimal_yaml() {
        let src = "\
active_profile: default
profiles:
  default:
    api_key: sk-ar-v1-test
    base_url: https://anyrouter.dev/api
    pinned_preset: \"@preset/coding-stack\"
    default_model: auto
    timeout_ms: 3000000
";
        let cfg = parse_config(src);
        assert_eq!(
            cfg.profiles.get("default").unwrap().api_key.as_deref(),
            Some("sk-ar-v1-test")
        );
        let again = parse_config(&serialize_config(&cfg));
        assert_eq!(
            again.profiles.get("default").unwrap().api_key.as_deref(),
            Some("sk-ar-v1-test")
        );
    }

    /// The `tools:` block 0.1.45 wrote: every field of every agent in the
    /// table, plus the `tools.codex` an older release left behind.
    fn legacy_tools_block() -> String {
        let mut out = String::from("tools:\n");
        for agent in crate::agents::AGENTS {
            let t = ToolConfig::from(agent);
            out.push_str(&format!(
                "  {}:\n    command: {}\n    base_url_env: {}\n    auth_env: {}\n    model_env: {}\n    base_suffix: {}\n    enable_gateway_model_discovery: {}\n    shadow_env: {}\n",
                agent.id,
                t.command,
                t.base_url_env,
                t.auth_env,
                t.model_env.as_deref().unwrap_or("null"),
                if t.base_suffix.is_empty() { "\"\"" } else { &t.base_suffix },
                t.enable_gateway_model_discovery,
                t.shadow_env.as_deref().unwrap_or("null"),
            ));
        }
        out
    }

    const ONE_ACCOUNT: &str =
        "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-test\n";

    #[test]
    fn a_default_config_writes_no_tools_block() {
        // WHY: a saved default outranks a better one in a later release.
        let out = serialize_config(&parse_config(ONE_ACCOUNT));
        assert!(!out.contains("tools:"), "{out}");
        assert!(out.lines().count() < 10, "{out}");
    }

    #[test]
    fn a_changed_tool_command_writes_only_that_key() {
        let src = format!("{ONE_ACCOUNT}tools:\n  claude:\n    command: /opt/claude/bin/claude\n");
        let out = serialize_config(&parse_config(&src));
        assert!(
            out.ends_with("tools:\n  claude:\n    command: /opt/claude/bin/claude\n"),
            "{out}"
        );
        assert_eq!(parse_config(&out), parse_config(&src));
    }

    #[test]
    fn writing_the_config_again_changes_nothing() {
        let src = format!(
            "{ONE_ACCOUNT}tools:\n  claude:\n    command: c\n    base_suffix: \"\"\n    yolo: true\n  codex:\n    command: /opt/codex/bin/codex\n"
        );
        let once = serialize_config(&parse_config(&src));
        assert_eq!(serialize_config(&parse_config(&once)), once);
    }

    #[test]
    fn a_file_written_by_0_1_45_reads_the_same_and_is_rewritten_short() {
        let legacy = format!(
            "{ONE_ACCOUNT}{}",
            legacy_tools_block()
                .replacen(
                    "  claude:\n    command: claude",
                    "  claude:\n    command: /opt/claude",
                    1
                )
                .replacen(
                    "  codex:\n    command: codex",
                    "  codex:\n    command: /opt/codex/bin/codex",
                    1
                )
        );
        let cfg = parse_config(&legacy);
        let short = serialize_config(&cfg);
        assert_eq!(parse_config(&short), cfg, "{short}");
        assert!(
            short.lines().count() < legacy.lines().count() / 4,
            "{short}"
        );
        // WHY: the TypeScript CLI shares the file; codex keys must survive.
        assert!(
            short.contains("  codex:\n    command: /opt/codex/bin/codex"),
            "{short}"
        );
        assert!(short.contains("command: /opt/claude"), "{short}");
        assert!(!short.contains("shadow_env"), "{short}");
    }

    #[test]
    fn an_override_back_to_empty_is_kept() {
        // A builtin `base_suffix: /v1` that the user cleared must stay cleared.
        let src =
            format!("{ONE_ACCOUNT}tools:\n  pi:\n    base_suffix: \"\"\n    model_env: null\n");
        let cfg = parse_config(&src);
        let out = serialize_config(&cfg);
        assert!(out.contains("base_suffix: \"\""), "{out}");
        assert_eq!(parse_config(&out), cfg);
    }

    #[test]
    fn serialize_keeps_management_key_and_last_tool() {
        let src = "\
active_profile: work
last_tool: claude
profiles:
  work:
    api_key: sk-ar-v1-test
    management_key: ak_mgmt
    default_tool: codex
    default_model: anthropic/claude-sonnet-4.6
";
        let cfg = parse_config(src);
        assert_eq!(cfg.last_tool.as_deref(), Some("claude"));
        let p = cfg.profiles.get("work").unwrap();
        assert_eq!(p.management_key.as_deref(), Some("ak_mgmt"));
        assert_eq!(p.default_tool.as_deref(), Some("codex"));
        let again = parse_config(&serialize_config(&cfg));
        assert_eq!(again.last_tool.as_deref(), Some("claude"));
        assert_eq!(
            again
                .profiles
                .get("work")
                .unwrap()
                .management_key
                .as_deref(),
            Some("ak_mgmt")
        );
    }

    #[test]
    fn serialize_keeps_claude_aliases() {
        let src = "\
active_profile: default
profiles:
  default:
    api_key: sk-ar-v1-test
    default_model: anyrouter/auto
    claude_haiku: z-ai/glm-4.7-flash
    claude_sonnet: anthropic/claude-sonnet-4.6
    claude_opus: anthropic/claude-opus-4.6
";
        let cfg = parse_config(src);
        let p = cfg.profiles.get("default").unwrap();
        assert_eq!(p.claude_haiku(), "z-ai/glm-4.7-flash");
        assert_eq!(p.claude_sonnet(), "anthropic/claude-sonnet-4.6");
        assert_eq!(p.claude_opus(), "anthropic/claude-opus-4.6");
        let again = parse_config(&serialize_config(&cfg));
        let p2 = again.profiles.get("default").unwrap();
        assert_eq!(p2.claude_haiku.as_deref(), Some("z-ai/glm-4.7-flash"));
        assert_eq!(p2.default_model.as_deref(), Some("anyrouter/auto"));
    }

    #[test]
    fn agents_section_roundtrips_per_agent_bindings() {
        let src = "\
active_profile: default
last_tool: claude
profiles:
  default:
    api_key: sk-ar-v1-default-key-aaaa
    default_model: auto
  work:
    api_key: sk-ar-v1-work-key-bbbb
    default_model: anthropic/claude-sonnet-4.6
agents:
  claude:
    profile: work
    api_key: sk-ar-v1-claude-key-cccc
    default_model: stealth/ox-alpha
  grok:
    default_model: grok-4
";
        let cfg = parse_config(src);
        let claude = cfg.agent_binding("claude").expect("claude binding");
        assert_eq!(claude.profile.as_deref(), Some("work"));
        assert_eq!(claude.api_key.as_deref(), Some("sk-ar-v1-claude-key-cccc"));
        assert_eq!(claude.default_model.as_deref(), Some("stealth/ox-alpha"));
        let grok = cfg.agent_binding("grok").expect("grok binding");
        assert_eq!(grok.profile, None);
        assert_eq!(grok.api_key, None);
        assert_eq!(grok.default_model.as_deref(), Some("grok-4"));
        assert!(cfg.agent_binding("codex").is_none());
        let yaml = serialize_config(&cfg);
        assert!(yaml.contains("agents:"), "{yaml}");
        assert!(yaml.contains("  claude:"), "{yaml}");
        assert!(
            yaml.contains("    default_model: stealth/ox-alpha"),
            "{yaml}"
        );
        let again = parse_config(&yaml);
        assert_eq!(
            again
                .agent_binding("claude")
                .and_then(|b| b.api_key.as_deref()),
            Some("sk-ar-v1-claude-key-cccc")
        );
        assert_eq!(
            again
                .agent_binding("grok")
                .and_then(|b| b.default_model.as_deref()),
            Some("grok-4")
        );
    }

    #[test]
    fn agents_section_roundtrips_routing_constraints() {
        let src = "\
active_profile: default
profiles:
  default:
    api_key: sk-ar-v1-test
    default_model: auto
agents:
  claude:
    default_model: anyrouter/auto
    provider:
      sort: exacto
    require_params: tools
    min_context: 1000000
  grok:
    default_model: anyrouter/free
";
        let cfg = parse_config(src);
        let claude = cfg.agent_binding("claude").expect("claude binding");
        assert!(claude.routing.wants_exacto());
        assert!(claude.routing.requires_tools());
        assert!(claude.routing.requires_1m_context());
        let body = claude.routing.extra_body_json().expect("body");
        assert!(body.contains("\"sort\":\"exacto\""), "{body}");
        assert!(body.contains("\"require_params\":[\"tools\"]"), "{body}");
        assert!(body.contains("\"min_context\":1000000"), "{body}");
        let grok = cfg.agent_binding("grok").expect("grok binding");
        assert!(grok.routing.is_empty());
        let yaml = serialize_config(&cfg);
        assert!(yaml.contains("      sort: exacto"), "{yaml}");
        assert!(yaml.contains("    require_params: tools"), "{yaml}");
        assert!(yaml.contains("    min_context: 1000000"), "{yaml}");
        let again = parse_config(&yaml);
        let claude2 = again.agent_binding("claude").expect("claude");
        assert!(claude2.routing.wants_exacto());
        assert!(claude2.routing.requires_tools());
        assert_eq!(claude2.routing.min_context, Some(1_000_000));
    }

    #[test]
    fn partial_tools_yaml_keeps_builtin_gateway_discovery() {
        // WHY: `tools.claude.command` alone must not flip discovery off.
        let cfg = parse_config(
            "\
active_profile: default
profiles:
  default:
    api_key: x
tools:
  claude:
    command: /opt/claude
",
        );
        let claude = cfg.tools.get("claude").expect("claude tool");
        assert_eq!(claude.command, "/opt/claude");
        assert!(
            claude.enable_gateway_model_discovery,
            "partial overlay wiped gateway discovery"
        );
        let yaml = serialize_config(&cfg);
        let again = parse_config(&yaml);
        assert!(
            again
                .tools
                .get("claude")
                .expect("roundtrip")
                .enable_gateway_model_discovery
        );
    }

    #[test]
    fn model_id_context_suffix_sets_min_context_floor() {
        assert_eq!(
            parse_context_window_suffix("anyrouter/auto[1m]"),
            Some(1_000_000)
        );
        assert_eq!(
            parse_context_window_suffix("anyrouter/auto[500k]"),
            Some(500_000)
        );
        assert_eq!(parse_context_window_suffix("anyrouter/auto"), None);
        let mut r = RoutingConstraints::default();
        r.apply_model_id_context_suffix("anyrouter/auto[500k]");
        r.apply_model_id_context_suffix("anyrouter/auto[1m]");
        assert_eq!(r.min_context, Some(1_000_000));
        let body = r.extra_body_json().expect("body");
        assert!(body.contains("\"min_context\":1000000"), "{body}");
        assert!(body.contains("\"provider\""), "{body}");
    }

    #[test]
    fn set_active_profile_rejects_unknown() {
        let cfg = parse_config("active_profile: default\nprofiles:\n  default:\n    api_key: x\n");
        assert!(set_active_profile(cfg, "missing").is_err());
    }

    #[test]
    fn mcp_auto_follows_the_workspace_by_default_and_roundtrips_off() {
        let missing =
            parse_config("active_profile: default\nprofiles:\n  default:\n    api_key: x\n");
        assert_eq!(missing.mcp_auto, None);
        assert!(!serialize_config(&missing).contains("mcp:"));
        let off = parse_config(
            "active_profile: default\nmcp:\n  auto: false\nprofiles:\n  default:\n    api_key: x\n",
        );
        assert_eq!(off.mcp_auto, Some(false));
        // Every launch rewrites the config, so the opt-out must survive it.
        let again = parse_config(&serialize_config(&off));
        assert_eq!(again.mcp_auto, Some(false));
        assert_eq!(again.profiles["default"].api_key.as_deref(), Some("x"));
    }

    #[test]
    fn show_uninstalled_is_off_by_default_and_survives_a_rewrite() {
        let missing =
            parse_config("active_profile: default\nprofiles:\n  default:\n    api_key: x\n");
        assert_eq!(missing.show_uninstalled, None);
        assert!(!serialize_config(&missing).contains("show_uninstalled"));
        let on = parse_config(
            "active_profile: default\nshow_uninstalled: true\nprofiles:\n  default:\n    api_key: x\n",
        );
        assert_eq!(on.show_uninstalled, Some(true));
        let again = parse_config(&serialize_config(&on));
        assert_eq!(again.show_uninstalled, Some(true));
    }

    #[test]
    fn telemetry_opt_out_survives_every_config_rewrite() {
        let missing =
            parse_config("active_profile: default\nprofiles:\n  default:\n    api_key: x\n");
        assert_eq!(missing.telemetry, None);
        assert!(!serialize_config(&missing).contains("telemetry:"));
        let off = parse_config(
            "active_profile: default\ntelemetry: false\nprofiles:\n  default:\n    api_key: x\n",
        );
        assert_eq!(off.telemetry, Some(false));
        assert_eq!(parse_config(&serialize_config(&off)).telemetry, Some(false));
    }

    #[test]
    fn auto_update_defaults_on_and_roundtrips_off() {
        let missing =
            parse_config("active_profile: default\nprofiles:\n  default:\n    api_key: x\n");
        assert!(missing.auto_update());
        assert_eq!(missing.auto_update, None);
        assert!(!serialize_config(&missing).contains("auto_update:"));

        let off = parse_config(
            "active_profile: default\nauto_update: false\nprofiles:\n  default:\n    api_key: x\n",
        );
        assert!(!off.auto_update());
        let again = parse_config(&serialize_config(&off));
        assert_eq!(again.auto_update, Some(false));
    }

    #[test]
    fn nested_update_auto_survives_a_rewrite() {
        // WHY: every launch rewrites the config; an opt-out it drops would
        // silently turn auto-update back on.
        let off = parse_config(
            "active_profile: default\nupdate:\n  auto: false\nprofiles:\n  default:\n    api_key: x\n",
        );
        assert_eq!(off.auto_update, Some(false));
        let written = serialize_config(&off);
        assert!(written.contains("update:\n  auto: false"), "{written}");
        assert_eq!(parse_config(&written).auto_update, Some(false));
    }

    #[test]
    fn channel_defaults_stable_and_roundtrips_beta() {
        let missing =
            parse_config("active_profile: default\nprofiles:\n  default:\n    api_key: x\n");
        assert_eq!(missing.channel(), "stable");
        assert_eq!(missing.channel, None);
        assert!(!serialize_config(&missing).contains("channel:"));

        let beta = parse_config(
            "active_profile: default\nchannel: beta\nprofiles:\n  default:\n    api_key: x\n",
        );
        assert_eq!(beta.channel(), "beta");
        let again = parse_config(&serialize_config(&beta));
        assert_eq!(again.channel.as_deref(), Some("beta"));

        let alias = parse_config(
            "active_profile: default\nupdate_channel: BETA\nprofiles:\n  default:\n    api_key: x\n",
        );
        assert_eq!(alias.channel(), "beta");
    }

    #[test]
    fn only_a_comment_line_counts_as_a_comment() {
        assert!(has_comments("a: 1\n  # note\n"));
        assert!(!has_comments("a: \"#not a comment\"\n"));
        assert!(!has_comments("a: 1\n"));
    }

    #[test]
    fn write_config_sets_owner_only_permissions_on_unix() {
        let dir = crate::test_dir::TestDir::new("anyr-cfg-test");
        let path = dir.join("config.yaml");
        let cfg = parse_config(
            "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-test\n",
        );
        write_config(&cfg, &path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "file mode {mode:o}");
            let dmode = std::fs::metadata(&dir).unwrap().permissions().mode();
            assert_eq!(dmode & 0o777, 0o700, "dir mode {dmode:o}");
        }
        // Content survived intact.
        assert_eq!(
            read_config(&path)
                .unwrap()
                .profiles
                .get("default")
                .unwrap()
                .api_key
                .as_deref(),
            Some("sk-ar-v1-test")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // WHY: chmod-after-write leaves a window where the key is world-readable;
    // a stale tmp with a loose mode must not leak into the final config either.
    #[cfg(unix)]
    #[test]
    fn write_config_ignores_loose_stale_tmp() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_dir::TestDir::new("anyr-cfg-stale");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        let tmp = dir.join("config.yaml.tmp");
        std::fs::write(&tmp, "stale").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o666)).unwrap();
        let cfg = parse_config("active_profile: default\nprofiles:\n  default:\n    api_key: x\n");
        write_config(&cfg, &path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("stale"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_config_leaves_no_tmp_file_behind() {
        let dir = crate::test_dir::TestDir::new("anyr-cfg-tmp");
        let path = dir.join("config.yaml");
        let cfg = parse_config("active_profile: default\nprofiles:\n  default:\n    api_key: x\n");
        write_config(&cfg, &path).unwrap();
        let entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["config.yaml".to_string()], "{entries:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rebind_agents_follows_a_rename_and_drops_a_removed_account() {
        let mut cfg = parse_config(
            "\
active_profile: default
profiles:
  default:
    api_key: sk-ar-v1-default-key-aaaa
  work:
    api_key: sk-ar-v1-work-key-bbbb
agents:
  claude:
    profile: work
  codex:
    profile: work
    default_model: openai/gpt-5.5
  grok:
    profile: default
",
        );
        assert_eq!(
            cfg.rebind_agents("work", Some("job")),
            vec!["claude".to_string(), "codex".to_string()]
        );
        assert_eq!(
            cfg.agent_binding("claude").unwrap().profile.as_deref(),
            Some("job")
        );
        assert_eq!(cfg.rebind_agents("job", None).len(), 2);
        assert!(
            cfg.agent_binding("claude").is_none(),
            "empty binding pruned"
        );
        let codex = cfg.agent_binding("codex").expect("model binding kept");
        assert_eq!(codex.profile, None);
        assert_eq!(codex.default_model.as_deref(), Some("openai/gpt-5.5"));
        assert_eq!(
            cfg.agent_binding("grok").unwrap().profile.as_deref(),
            Some("default")
        );
    }

    #[test]
    fn agent_binding_mut_does_not_clobber_sibling() {
        let mut cfg = parse_config(
            "\
active_profile: default
profiles:
  default:
    api_key: sk-ar-v1-test
    default_model: auto
",
        );
        cfg.agent_binding_mut("claude").default_model = Some("stealth/ox-alpha".into());
        cfg.agent_binding_mut("grok").default_model = Some("grok-4".into());
        cfg.agent_binding_mut("claude").default_model = Some("anthropic/claude-sonnet-4.6".into());
        assert_eq!(
            cfg.agent_binding("claude")
                .and_then(|b| b.default_model.as_deref()),
            Some("anthropic/claude-sonnet-4.6")
        );
        assert_eq!(
            cfg.agent_binding("grok")
                .and_then(|b| b.default_model.as_deref()),
            Some("grok-4")
        );
    }

    #[test]
    fn a_saved_agent_id_anyr_does_not_launch_is_no_preference() {
        // WHY: the TypeScript CLI shares this file and may save an id that is
        // not a launcher here (an editor such as cursor); the key stays, the
        // launcher skips it.
        let mut cfg = parse_config(
            "\
active_profile: default
last_tool: cursor
profiles:
  default:
    api_key: sk-ar-v1-test
    default_tool: cursor
",
        );
        assert_eq!(cfg.preferred_agent(None), None);
        cfg.last_tool = Some("pi".into());
        assert_eq!(cfg.preferred_agent(None).as_deref(), Some("pi"));
        assert_eq!(cfg.preferred_agent(Some("grok")).as_deref(), Some("grok"));
        assert_eq!(
            cfg.profiles["default"].default_tool.as_deref(),
            Some("cursor")
        );
    }
}

#[cfg(test)]
mod config_check_tests {
    use super::*;

    fn dir(name: &str) -> crate::test_dir::TestDir {
        let dir = crate::test_dir::TestDir::new(&format!("anyr-check-{name}"));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    const GOOD: &str =
        "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-secret\n";

    #[test]
    fn a_config_the_app_wrote_always_passes() {
        // WHY: the check must never reject what write_config produces, or
        // the first save would lock the user out of their own file.
        let mut cfg = parse_config(GOOD);
        cfg.auto_update = Some(false);
        cfg.mcp_auto = Some(true);
        cfg.profiles.insert("empty".into(), Profile::default());
        cfg.profiles
            .get_mut("default")
            .unwrap()
            .extra
            .insert("future".into(), YamlValue::String("a: \"b\" # c".into()));
        cfg.agents.insert(
            "opencode".into(),
            AgentBinding {
                args: vec!["--verbose".into()],
                routing: RoutingConstraints {
                    sort: Some("price".into()),
                    min_context: Some(1_000_000),
                    ..RoutingConstraints::default()
                },
                ..AgentBinding::default()
            },
        );
        let tool = ToolConfig {
            command: "/opt/bin/mytool".into(),
            ..ToolConfig::default()
        };
        cfg.tools.insert("mytool".into(), tool);
        let written = serialize_config(&cfg);
        assert!(
            written.contains("agents:") && written.contains("tools:"),
            "{written}"
        );
        assert_eq!(check_config(&written), Ok(()));
        assert_eq!(check_config(""), Ok(()));
        assert_eq!(check_config("profiles: {}\n"), Ok(()));
    }

    #[test]
    fn what_the_reader_would_skip_is_an_error_naming_the_line() {
        for (bad, line) in [
            (format!("{GOOD}profiles: [\n"), "line 5"),
            ("active_profile: x\nnot a pair\n".to_string(), "line 2"),
            // A block added at the end replaces the accounts above it.
            (
                format!("{GOOD}profiles:\n  work:\n    api_key: k\n"),
                "line 5",
            ),
            (format!("{GOOD}  default:\n"), "line 5"),
            ("profiles:\n  default: oops\n".to_string(), "line 2"),
            (
                "profiles:\n  default:\n    api_key: \"sk-ar\n".to_string(),
                "line 3",
            ),
        ] {
            let err = check_config(&bad).unwrap_err();
            assert!(err.starts_with(line), "{bad:?} -> {err}");
            assert!(!err.contains("sk-ar"), "a value must not be echoed: {err}");
        }
    }

    #[test]
    fn a_broken_file_is_an_error_and_a_missing_one_is_not() {
        let d = dir("load");
        let path = d.join("config.yaml");
        assert!(load_config(&path).unwrap().is_none());
        fs::write(&path, format!("{GOOD}profiles: [\n")).unwrap();
        let err = load_config(&path).unwrap_err();
        assert_eq!(err.path, path);
        assert!(err.detail.starts_with("line 5"), "{}", err.detail);
        assert!(err.to_string().contains("config edit"), "{err}");
        assert!(read_config(&path).is_err());
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn write_config_never_replaces_a_file_it_cannot_read() {
        // WHY: a writer that loaded an empty config because the file was
        // broken would otherwise wipe every saved key.
        let d = dir("write");
        let path = d.join("config.yaml");
        let broken = format!("{GOOD}profiles: [\n");
        fs::write(&path, &broken).unwrap();
        let err = write_config(&Config::default(), &path).unwrap_err();
        assert!(err.contains("line 5"), "{err}");
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
        fs::write(&path, GOOD).unwrap();
        write_config(&Config::default(), &path).unwrap();
        let _ = fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod unread_key_tests {
    use super::*;

    #[test]
    fn keys_this_build_does_not_read_round_trip_with_their_type() {
        let src = "\
active_profile: default
ts_str_number: \"007\"
ts_str_bool: \"true\"
ts_int: 5
ts_null: null
ts_map:
  one: 1
  deeper:
    two: \"x: y\"
update:
  auto: false
  ts_interval: 7
mcp:
  ts_only: yes-ish
profiles:
  default:
    api_key: sk-ar-v1-a
    ts_map:
      k: v
agents:
  claude:
    ts_only_agent_key: kept
";
        let config = parse_config(src);
        assert!(
            config.agents.contains_key("claude"),
            "an entry holding only unread keys is kept"
        );
        let again = parse_config(&serialize_config(&config));
        assert_eq!(again, config);
        assert_eq!(
            config.extra.get("ts_str_number"),
            Some(&YamlValue::String("007".into()))
        );
        assert_eq!(
            config.extra.get("ts_str_bool"),
            Some(&YamlValue::String("true".into()))
        );
        assert_eq!(config.extra.get("ts_int"), Some(&YamlValue::Int(5)));
        let out = serialize_config(&config);
        // A string that reads as another type stays quoted.
        assert!(out.contains("ts_str_number: \"007\""), "{out}");
        assert!(out.contains("ts_str_bool: \"true\""), "{out}");
        assert!(out.contains("    two: \"x: y\""), "{out}");
    }
}
