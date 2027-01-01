use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use crate::config::{resolve_config_path, write_config};
use crate::key::load_config_if_present;
use crate::parse::{get_string_flag, FlagValue, ParsedArgs};
use crate::spawn::{canonical_tool, resolve_tool};

#[cfg(feature = "native")]
pub(crate) fn tui_wants_dump(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> bool {
    crate::tui::wants_dump(parsed, env)
}

#[cfg(not(feature = "native"))]
pub(crate) fn tui_wants_dump(_parsed: &ParsedArgs, _env: &BTreeMap<String, String>) -> bool {
    false
}

/// The flags `anyr <agent>` keeps for itself. Every other flag goes to the
/// agent unchanged and in order; `--` sends the rest raw, so an agent flag
/// spelled like one of these can still reach it. `--json` is anyr's own
/// output flag (never sent to the agent; `-- --json` reaches it).
pub(crate) const LAUNCH_FLAGS: &[&str] = &[
    "model",
    "effort",
    "profile",
    "preset",
    "key",
    "base-url",
    "command-path",
    "config",
    "timeout",
    "plaintext",
    "dry-run",
    "json",
    "yes",
    "ok",
    "device",
    "device-code",
    "paste",
    "install",
    "yolo",
    "skills-off",
    "tools-off",
    "no-mcp",
];

/// `LAUNCH_FLAGS` and the team roles, for an agent that can run a team.
const TEAM_LAUNCH_FLAGS: &[&str] = &{
    let mut all = [""; LAUNCH_FLAGS.len() + 3];
    (all[0], all[1], all[2]) = ("think", "code", "fast");
    let mut i = 0;
    while i < LAUNCH_FLAGS.len() {
        all[i + 3] = LAUNCH_FLAGS[i];
        i += 1;
    }
    all
};

/// Claude Code also takes the `/model` alias flags and hubs.
const CLAUDE_LAUNCH_FLAGS: &[&str] = &[
    "model",
    "effort",
    "haiku",
    "sonnet",
    "opus",
    "fable",
    "think",
    "code",
    "fast",
    "profile",
    "preset",
    "key",
    "base-url",
    "command-path",
    "claude-path",
    "config",
    "timeout",
    "plaintext",
    "dry-run",
    "json",
    "yes",
    "ok",
    "device",
    "device-code",
    "paste",
    "hub",
    "install",
    "yolo",
    "skills-off",
    "tools-off",
    "no-mcp",
];

/// `anyr pool` launches Poolside or, with a subcommand, reads pool health (`--json`).
pub(crate) const POOL_FLAGS: &[&str] = &[
    "model",
    "effort",
    "profile",
    "preset",
    "key",
    "base-url",
    "command-path",
    "config",
    "timeout",
    "plaintext",
    "dry-run",
    "yes",
    "ok",
    "device",
    "device-code",
    "paste",
    "install",
    "yolo",
    "skills-off",
    "tools-off",
    "no-mcp",
    "json",
];

/// Flags anyr owns on a launcher, or None when `command` is not one.
pub(crate) fn launch_flags(command: &str) -> Option<&'static [&'static str]> {
    Some(match canonical_command(command) {
        "claude" => CLAUDE_LAUNCH_FLAGS,
        "pool" => POOL_FLAGS,
        c if crate::team::supports(c) => TEAM_LAUNCH_FLAGS,
        c if crate::agents::IDS.contains(&c) => LAUNCH_FLAGS,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CmdKind {
    Implemented,
    Stub,
    HelpOnly,
}

pub(crate) fn cmd_kind(command: &str) -> Option<CmdKind> {
    let c = canonical_command(command);
    Some(match c {
        "setup" | "login" | "auth" | "agents" | "menu" | "models" | "config" | "keys"
        | "whoami" | "status" | "logout" | "account" | "usage" | "upgrade" | "onboard" | "impl"
        | "plan" | "fix" | "deploy" | "cp" | "relay" | "machine" | "decision" | "commands"
        | "api" | "completion" | "byok" | "publish" | "apps" | "artifact" | "chat" | "logs"
        | "transactions" | "credits" | "stats" | "embed" | "extract" | "generation" | "presets"
        | "mcp" | "eval" | "task" | "delegate" | "schema" | "telemetry" | "report" | "sandbox"
        | "prompt" | "acp" | "t3" => CmdKind::Implemented,
        c if crate::agents::IDS.contains(&c) => CmdKind::Implemented,
        "cursor" | "cline" | "windsurf" => CmdKind::HelpOnly,
        "audit" | "skills" => CmdKind::Stub,
        _ => return None,
    })
}

pub(crate) fn known_command(command: &str) -> bool {
    cmd_kind(command).is_some()
}

pub(crate) fn canonical_command(command: &str) -> &str {
    match command {
        "update" => "upgrade",
        "implement" => "impl",
        "decisions" | "systemone" => "decision",
        "model" => "models",
        "agent" => "agents",
        "gen" => "generation",
        "artifacts" => "artifact",
        "profile" => "account",
        other => canonical_tool(other),
    }
}

/// Public command surface (name, one-line description). Drives shell
/// completion; a test keeps it in sync with `cmd_kind`, and another keeps the
/// launch rows in step with `agents::AGENTS`. A const, not built from the
/// agent table at run time, which cost 3 KB of binary.
pub(crate) const COMMANDS: &[(&str, &str)] = &[
    ("login", "Sign in to AnyRouter"),
    ("setup", "Alias of login"),
    ("logout", "Remove the stored key"),
    ("whoami", "Show the signed-in account"),
    ("status", "Alias of whoami"),
    ("claude", "Launch Claude Code"),
    ("cc", "Alias of claude"),
    ("codex", "Launch Codex"),
    ("opencode", "Launch OpenCode"),
    ("pi", "Launch Pi"),
    ("fx", "Launch fx"),
    ("grok", "Launch Grok Build"),
    ("pool", "Launch Poolside"),
    ("poolside", "Alias of pool"),
    ("qwen", "Launch Qwen Code"),
    ("goose", "Launch Goose"),
    ("aider", "Launch Aider"),
    ("crush", "Launch Crush"),
    ("kilo", "Launch Kilo Code"),
    (
        "acp",
        "Run an agent over ACP for T3 Code, Zed and other apps",
    ),
    ("t3", "Set up T3 Code with AnyRouter and start it"),
    ("api", "Dashboard from the terminal; raw calls like gh api"),
    ("publish", "Publish a JSON document or a page to an app"),
    ("apps", "Manage what you published to apps"),
    ("decision", "Structured decisions (Decisions API)"),
    ("models", "List catalog and set the default"),
    ("model", "Alias of models"),
    ("agent", "Alias of agents"),
    ("usage", "Credits remaining"),
    ("credits", "Credit balance and history"),
    ("stats", "Usage analytics; --json is the API's own JSON"),
    ("logs", "Recent requests, failures and sessions"),
    ("generation", "Cost, provider and timing of one call"),
    ("gen", "Alias of generation"),
    ("presets", "Saved routing presets"),
    ("prompt", "Find, read, vote on and review shared prompts"),
    ("mcp", "Call MCP tools, or wire the gateway into an agent"),
    ("transactions", "Credit ledger (purchases, usage, refunds)"),
    (
        "chat",
        "Ask a model: prompt, stdin or a REPL; --json for scripts",
    ),
    ("embed", "Embed text (args, --file or stdin)"),
    ("extract", "Extract structured JSON from files"),
    ("eval", "Compare one prompt across models"),
    ("task", "Plan with one model, implement with another"),
    ("delegate", "Hand a task to another coding agent"),
    ("keys", "Manage API keys"),
    (
        "byok",
        "Provider keys (BYOK); --donate shares one with the pool",
    ),
    ("artifact", "Publish a file or folder to a shareable URL"),
    ("artifacts", "Alias of artifact"),
    ("agents", "Per-agent model, account, key and args"),
    ("account", "Manage multiple accounts"),
    ("profile", "Alias of account"),
    ("auth", "Authenticate with AnyRouter"),
    ("config", "Print current settings"),
    ("menu", "Launcher (default with no command on a terminal)"),
    ("onboard", "Paste-ready prompts for coding agents"),
    ("impl", "Onboard: implement"),
    ("plan", "Onboard: plan"),
    ("fix", "Onboard: fix"),
    ("deploy", "Onboard: deploy"),
    ("cp", "Onboard: commit and push"),
    (
        "relay",
        "Serve this machine's local models through AnyRouter",
    ),
    (
        "machine",
        "Let your account run coding agents here, read-only",
    ),
    ("upgrade", "Update anyr"),
    ("update", "Alias of upgrade"),
    ("completion", "Shell completion script"),
    ("commands", "Full command map"),
    ("schema", "Typed command map for agents (JSON)"),
    ("telemetry", "Anonymous usage pings: status, on, off, reset"),
    (
        "sandbox",
        "Coding agent and open-weight model in a private cloud sandbox",
    ),
    ("report", "Redacted bug report; --file opens a GitHub issue"),
    ("help", "Show help"),
];

pub(crate) fn canonical_name(command: &str) -> &str {
    canonical_command(command)
}

/// Known values for a value-taking flag (completion only; never networked).
pub(crate) fn value_choices(flag: &str, env: &BTreeMap<String, String>) -> Vec<String> {
    let owned = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect();
    match flag {
        "effort" => owned(crate::spawn::REASONING_LEVELS),
        "agent" | "tool" | "to" | "from" => owned(crate::agents::IDS),
        "channel" => owned(&["stable", "beta"]),
        "model" | "haiku" | "sonnet" | "opus" | "fable" | "think" | "code" | "fast" => {
            owned(&["auto"])
        }
        "profile" => {
            crate::key::load_config_if_present(&crate::config::resolve_config_path(None, env))
                .map(|c| c.profiles.keys().cloned().collect())
                .unwrap_or_default()
        }
        _ => Vec::new(),
    }
}

/// Levenshtein distance in chars.
pub(crate) fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != *cb);
            cur.push((prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Closest known command for a typo (edit distance ≤ 2, or a unique prefix).
pub(crate) fn suggest_command(input: &str) -> Option<&'static str> {
    let dist = edit_distance;
    let names = COMMANDS.iter().map(|(n, _)| *n);
    let mut prefix = names
        .clone()
        .filter(|n| n.starts_with(input) && input.len() >= 2);
    if let (Some(only), None) = (prefix.next(), prefix.next()) {
        return Some(only);
    }
    names
        .map(|n| (dist(input, n), n))
        .filter(|(d, _)| *d <= 2)
        .min_by_key(|(d, _)| *d)
        .map(|(_, n)| n)
}

pub(crate) fn allowed_flags(command: &str) -> Option<&'static [&'static str]> {
    let canonical = canonical_command(command);
    Some(match canonical {
        "login" | "setup" => &[
            "key",
            "key-stdin",
            "preset",
            "profile",
            "base-url",
            "timeout",
            "config",
            "plaintext",
            "device",
            "device-code",
            "paste",
            "yes",
        ],
        "models" => &[
            "profile", "config", "json", "key", "base-url", "pick", "haiku", "sonnet", "opus",
            "fable", "agent", "dump-tui", "free", "type", "owner", "search", "sort",
        ],
        "usage" => &["profile", "base-url", "config", "json", "key", "no-detail"],
        "credits" => &[
            "profile",
            "base-url",
            "config",
            "json",
            "key",
            "no-detail",
            "limit",
            "type",
        ],
        "decision" => &[
            "model",
            "state",
            "questions",
            "stdin",
            "json",
            "key",
            "profile",
            "base-url",
            "config",
        ],
        "whoami" => &["profile", "config", "json", "key", "base-url", "verbose"],
        "config" => &[
            "config", "json", "key", "base-url", "profile", "dump-tui", "pick", "verbose",
        ],
        "account" => &[
            "yes",
            "key-stdin",
            "config",
            "profile",
            "key",
            "preset",
            "base-url",
            "timeout",
            "plaintext",
            "device",
            "device-code",
            "paste",
            "agent",
            "clear",
        ],
        "logs" => &[
            "profile", "base-url", "config", "json", "key", "limit", "model", "status",
        ],
        "stats" => &[
            "profile", "base-url", "config", "json", "key", "period", "from", "to", "days",
            "limit", "range",
        ],
        "generation" => &["profile", "base-url", "config", "json", "key"],
        "mcp" => &[
            "profile", "base-url", "config", "json", "key", "print", "show-key", "limit", "yes",
        ],
        "presets" => &[
            "profile",
            "base-url",
            "config",
            "json",
            "key",
            "model",
            "fallback",
            "sort",
            "name",
            "description",
            "yes",
            "if-exists",
        ],
        "transactions" => &[
            "profile", "base-url", "config", "json", "key", "limit", "type",
        ],
        "embed" => &[
            "model",
            "dimensions",
            "file",
            "json",
            "key",
            "profile",
            "base-url",
            "config",
        ],
        "extract" => &[
            "model", "schema", "fields", "prompt", "key", "profile", "base-url", "config",
        ],
        "eval" => &[
            "model",
            "file",
            "prompts",
            "max-tokens",
            "concurrency",
            "full",
            "json",
            "key",
            "profile",
            "base-url",
            "config",
        ],
        "chat" => &[
            "model",
            "system",
            "effort",
            "footer",
            "yolo",
            "auto-approve",
            "no-tools",
            "max-turns",
            "key",
            "profile",
            "base-url",
            "config",
            "json",
            "no-stream",
        ],
        "skills" => &["profile", "config", "hub", "json", "dry-run", "source"],
        "relay" => &[
            "target",
            "token",
            "url",
            "verbose",
            "name",
            "pool",
            "no-pool",
            "no-launch",
            "model",
            "all",
            "max-concurrency",
            "detach",
            "json",
            "quiet",
            "follow",
            "lines",
            "yes",
            "devices",
            "profile",
            "config",
            "key",
            "base-url",
        ],
        "task" => &[
            "plan-model",
            "do-model",
            "profile",
            "base-url",
            "config",
            "key",
            "yes",
            "json",
        ],
        "delegate" => &[
            "to",
            "from",
            "model",
            "profile",
            "base-url",
            "config",
            "key",
            "yes",
            "dry-run",
            "command-path",
        ],
        "acp" => &[
            "model",
            "profile",
            "base-url",
            "config",
            "key",
            "dry-run",
            "yes",
            "command-path",
        ],
        "t3" => &[
            "model",
            "profile",
            "config",
            "no-launch",
            "remove",
            "dry-run",
            "yes",
            "json",
        ],
        "keys" => &[
            "profile",
            "base-url",
            "config",
            "json",
            "yes",
            "agent",
            "key",
            "limit",
            "reset",
            "endpoints",
            "expires",
            "quiet",
            "disable",
            "enable",
            "name",
            "if-missing",
            "if-exists",
        ],
        "audit" => &["profile", "config", "json", "launches", "tool", "limit"],
        "logout" => &["profile", "config", "json"],
        "agents" => &[
            "config",
            "json",
            "model",
            "profile",
            "key-stdin",
            "args",
            "key",
            "all",
            "yes",
        ],
        "auth" => &[
            "key",
            "key-stdin",
            "preset",
            "profile",
            "base-url",
            "timeout",
            "config",
            "plaintext",
            "device",
            "device-code",
            "paste",
            "yes",
            "json",
            "masked",
            "verbose",
            "local",
        ],
        "prompt" => &[
            "rating", "file", "limit", "page", "category", "sort", "key", "profile", "base-url",
            "config", "json",
        ],
        "menu" => &["dump-tui", "config", "profile", "key", "base-url"],
        "api" => crate::api::FLAGS,
        "publish" => crate::publish::PUBLISH_FLAGS,
        "apps" => crate::publish::APPS_FLAGS,
        "completion" | "schema" => &[],
        "telemetry" => &["json", "dry-run"],
        #[cfg(feature = "native")]
        "sandbox" => crate::sandbox::cli::FLAGS,
        "report" => &["json", "last", "title", "file", "yes"],
        "onboard" | "impl" | "plan" | "fix" | "deploy" | "cp" => &["json", "copy"],
        "upgrade" => &[
            "check", "channel", "fixture", "dry-run", "yes", "auto", "force", "beta", "stable",
            "status", "rollback", "json",
        ],
        c if crate::agents::IDS.contains(&c) => return launch_flags(c),
        "cursor" | "cline" | "windsurf" => &["profile", "key", "base-url", "config", "yes"],
        "byok" => &[
            "profile",
            "config",
            "base-url",
            "json",
            "yes",
            "donate",
            "key-stdin",
            "if-exists",
        ],
        "artifact" => crate::artifact::FLAGS,
        _ => return None,
    })
}

pub(crate) fn assert_known_flags(
    command: &str,
    flags: &HashMap<String, FlagValue>,
    allowed: &[&str],
) -> Result<(), String> {
    for name in flags.keys() {
        // Global on every command: --help, --json (errors as JSON even where
        // the output has no JSON form) and --quiet. `ANYROUTER_BASE_URL` is
        // carried as a flag no command lists.
        if matches!(name.as_str(), "help" | "json" | "quiet")
            || name == crate::key::ENV_BASE_URL_FLAG
        {
            continue;
        }
        if !allowed.contains(&name.as_str()) {
            return Err(format!("Unknown flag --{name} for \"{command}\"."));
        }
    }
    Ok(())
}

/// Usage errors carry this prefix so `usage_exit` exits 2 instead of 1.
pub(crate) const USAGE: &str = "\u{0}usage\u{0}";

/// Map a `USAGE`-prefixed error to exit 2 (printed without the prefix).
pub(crate) fn usage_exit(result: Result<i32, String>) -> Result<i32, String> {
    match result {
        Err(e) if e.starts_with(USAGE) => {
            crate::exit::print(crate::exit::USAGE, &e[USAGE.len()..]);
            Ok(crate::exit::USAGE)
        }
        other => other,
    }
}

pub(crate) fn wants_help(parsed: &ParsedArgs) -> bool {
    parsed.flag_true("help")
        || parsed
            .passthrough
            .iter()
            .any(|a| a == "-h" || a == "--help")
}

pub(crate) fn help_topic(parsed: &ParsedArgs) -> String {
    match parsed.command.as_str() {
        "auth" => parsed
            .passthrough
            .iter()
            .find(|s| *s != "-h" && *s != "--help")
            .cloned()
            .unwrap_or_else(|| "auth".into()),
        "model" => "models".into(),
        "agent" => "agents".into(),
        "gen" => "generation".into(),
        "artifacts" => "artifact".into(),
        "profile" => "account".into(),
        other => other.to_string(),
    }
}

pub(crate) fn shift_passthrough(parsed: &ParsedArgs) -> ParsedArgs {
    let mut next = parsed.clone();
    if !next.passthrough.is_empty() {
        next.passthrough.remove(0);
        next.raw_from = next.raw_from.map(|r| r.saturating_sub(1));
    }
    next
}

/// Every caller passes a `Usage: ...` line, so it is a usage error (exit 2).
pub(crate) fn hint(template: &str) -> String {
    format!("{USAGE}{}", with_bin(template))
}

/// `{bin}` filled in, for text that is printed. `hint` also marks an `Err` as
/// bad usage, in bytes that must not reach a terminal.
pub(crate) fn with_bin(template: &str) -> String {
    template.replace("{bin}", &crate::help::invoked_bin())
}

pub(crate) fn stub(command: &str) -> Result<i32, String> {
    Err(format!(
        "\"{command}\" is not yet implemented in the native CLI. Run \"{} --help\" for available commands, or \"{} onboard\" for agent paste prompts.",
        crate::help::invoked_bin(),
        crate::help::invoked_bin(),
    ))
}

pub(crate) fn config_path(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> PathBuf {
    resolve_config_path(get_string_flag(&parsed.flags, "config").as_deref(), env)
}

pub(crate) fn tool_command_for(path: &Path, id: &str) -> String {
    let cfg = load_config_if_present(path);
    resolve_tool(cfg.as_ref(), id)
        .map(|t| t.command)
        .unwrap_or_else(|_| id.to_string())
}

pub(crate) fn catalog_lookup_enabled(env: &BTreeMap<String, String>) -> bool {
    !matches!(
        env.get("ANYR_NO_CATALOG").map(|s| s.as_str()),
        Some("1" | "true" | "TRUE" | "yes")
    )
}

pub(crate) fn persist_tool_command(path: &Path, id: &str, command: &str) -> Result<(), String> {
    let builtin = resolve_tool(None, id)
        .map(|t| t.command)
        .unwrap_or_else(|_| id.to_string());
    if !crate::install::should_persist_command(command, &builtin) {
        return Ok(());
    }
    let mut cfg = load_config_if_present(path).unwrap_or_default();
    let mut tool = resolve_tool(Some(&cfg), id)?;
    tool.command = command.to_string();
    cfg.tools.insert(id.to_string(), tool);
    write_config(&cfg, path)
}

/// How long the launcher waits for each account lookup. It runs on a
/// background thread, so a slow network never holds up the first frame.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub(crate) const LOOKUP_DEADLINE: std::time::Duration = std::time::Duration::from_secs(8);

/// Account lookups running on background threads right now.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
static LOOKUPS_RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Whether an account lookup is still running, so a driver that no worker can
/// wake knows to look for its report soon.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub(crate) fn lookups_running() -> bool {
    LOOKUPS_RUNNING.load(std::sync::atomic::Ordering::SeqCst) > 0
}

/// Counts one running lookup until it is dropped, even if the thread panics.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
struct LookupRunning;

impl LookupRunning {
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    fn start() -> Self {
        LOOKUPS_RUNNING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Self
    }
}

impl Drop for LookupRunning {
    fn drop(&mut self) {
        LOOKUPS_RUNNING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// One lookup's outcome over time: the last good value, kept when a later
/// refresh fails, and why the latest try failed (`None` when it worked).
#[derive(Clone)]
pub(crate) struct Looked<T> {
    good: Option<T>,
    failed: Option<String>,
}

impl<T: Clone> Looked<T> {
    fn none() -> Self {
        Self {
            good: None,
            failed: None,
        }
    }

    /// Record a result. The failure text is stripped of its exit-code tag
    /// here, so nothing downstream can show one.
    fn take(&mut self, result: Result<T, String>) {
        match result {
            Ok(v) => {
                self.good = Some(v);
                self.failed = None;
            }
            Err(e) => self.failed = Some(crate::exit::classify(&e).1),
        }
    }

    /// The value, only when the latest try worked.
    pub(crate) fn fresh(&self) -> Option<&T> {
        self.good.as_ref().filter(|_| self.failed.is_none())
    }

    pub(crate) fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    pub(crate) fn remote(&self) -> crate::launcher::Remote<T> {
        use crate::launcher::Remote;
        match (&self.good, &self.failed) {
            (Some(v), None) => Remote::Ready(v.clone()),
            (Some(v), Some(why)) => Remote::Stale(v.clone(), why.clone()),
            (None, Some(why)) => Remote::Failed(why.clone()),
            // Asked for, not answered yet.
            (None, None) => Remote::Loading,
        }
    }
}

#[cfg_attr(not(feature = "native"), allow(dead_code))]
#[derive(Clone)]
pub(crate) struct CreditsCache {
    pub(crate) value: Looked<String>,
    /// Spend since midnight UTC, from the same `/v1/credits` answer.
    pub(crate) today: Looked<String>,
    pub(crate) me: Looked<crate::http::MeInfo>,
    pub(crate) key: Looked<crate::http::KeyInfo>,
    pub(crate) gen: u64,
    /// The account the lookups are for (`identity::entry`), empty when none.
    owner: String,
    /// The newest lookup started. A worker whose number is older, or whose
    /// account is not `owner`, is answering a question nobody asks any more.
    ask: u64,
}

impl CreditsCache {
    pub(crate) fn fresh() -> Self {
        Self {
            value: Looked::none(),
            today: Looked::none(),
            me: Looked::none(),
            key: Looked::none(),
            gen: 0,
            owner: String::new(),
            ask: 0,
        }
    }

    /// Start a lookup for `owner`, and return its number. `forget` also drops
    /// what the cache holds, for a different account; so does an `owner` that
    /// is not the one the cache holds, such as the same account under a key
    /// edited since. Any lookup started before this one can no longer publish.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    pub(crate) fn begin(&mut self, owner: &str, forget: bool) -> u64 {
        let ask = self.ask + 1;
        if forget || self.owner != owner {
            *self = CreditsCache::fresh();
        }
        self.owner = owner.to_string();
        self.ask = ask;
        ask
    }

    /// Look up identity, key and balance again. A lookup that fails leaves
    /// the earlier good value in place.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    ///
    /// `want_key_name` also asks for the key's name (`/v1/key`).
    ///
    /// All of it shares one `LOOKUP_DEADLINE`. `/v1/me` goes first and `early`
    /// gets the cache the moment it answers, so who you are shows before the
    /// rest does; the balance (when `/v1/me` had none) and the key's name then
    /// load side by side. The caller publishes the final state.
    pub(crate) fn refresh(
        &mut self,
        base_url: &str,
        api_key: Option<&str>,
        want_key_name: bool,
        early: &mut dyn FnMut(&CreditsCache),
    ) {
        use crate::http::{fetch_credits_within, fetch_key_within, fetch_me_within, format_usd};
        use std::time::{Duration, Instant};
        match api_key {
            Some(key) => {
                let deadline = Instant::now() + LOOKUP_DEADLINE;
                let left = || deadline.saturating_duration_since(Instant::now());
                // What a lookup reads when the deadline passed before it started.
                let expired = |path: &str| {
                    crate::http::lookup_expired(&crate::http::join_api(base_url, path))
                };
                let me = fetch_me_within(base_url, key, left());
                // /v1/me carries email + username + balance in one call; fall
                // back to /v1/credits when it has no balance (older gateway).
                let from_me = me.as_ref().ok().and_then(|m| m.balance).map(format_usd);
                self.me.take(me);
                if let Some(balance) = &from_me {
                    self.value.take(Ok(balance.clone()));
                }
                self.gen = self.gen.saturating_add(1);
                early(self);
                let (credits, key_info) = std::thread::scope(|s| {
                    // WHY: /v1/credits also carries today's spend, so it is asked
                    // even when /v1/me had the balance.
                    let credits = Some(s.spawn(|| match left() {
                        t if t < Duration::from_millis(50) => Err(expired("/v1/credits")),
                        t => fetch_credits_within(base_url, key, t),
                    }));
                    let key_info = want_key_name.then(|| {
                        s.spawn(|| match left() {
                            t if t < Duration::from_millis(50) => Err(expired("/v1/key")),
                            t => fetch_key_within(base_url, key, t),
                        })
                    });
                    const STOPPED: &str = "The lookup stopped unexpectedly.";
                    (
                        credits.map(|h| h.join().unwrap_or_else(|_| Err(STOPPED.into()))),
                        key_info.map(|h| h.join().unwrap_or_else(|_| Err(STOPPED.into()))),
                    )
                });
                if let Some(credits) = credits {
                    if from_me.is_none() {
                        self.value.take(
                            credits
                                .clone()
                                .map(|c| format_usd(c["balance"].as_f64().unwrap_or(0.0))),
                        );
                    }
                    self.today.take(credits.and_then(|c| {
                        c["today_cost"]
                            .as_f64()
                            .map(format_usd)
                            .ok_or_else(|| "no spend reported".to_string())
                    }));
                }
                if let Some(key_info) = key_info {
                    self.key.take(key_info);
                }
            }
            None => {
                self.today.take(Err("No API key.".into()));
                self.me.take(Err("No API key.".into()));
                self.key.take(Err("No API key.".into()));
                self.value.take(Err("No API key.".into()));
            }
        }
        self.gen = self.gen.saturating_add(1);
    }
}

#[cfg(test)]
mod lookup_tests {
    use super::*;

    #[test]
    fn a_retry_after_the_key_changed_forgets_the_old_accounts_answer() {
        // WHY: `r` after editing the key kept the old key's email and balance
        // on screen while the new key's lookup ran, and kept them if it failed.
        use crate::launcher::Remote;
        let mut cache = CreditsCache::fresh();
        cache.begin("default:old", true);
        cache.value.take(Ok("$5.00".into()));
        cache.begin("default:old", false);
        assert_eq!(
            cache.value.remote(),
            Remote::Ready("$5.00".into()),
            "the same key keeps its last answer while it refreshes"
        );
        cache.begin("default:new", false);
        assert_eq!(cache.value.remote(), Remote::Loading);
    }

    #[test]
    fn a_failed_lookup_keeps_the_last_good_value_and_says_why_without_a_tag() {
        use crate::launcher::Remote;
        let mut v: Looked<String> = Looked::none();
        assert_eq!(v.remote(), Remote::Loading);
        v.take(Ok("$5.00".into()));
        assert_eq!(v.remote(), Remote::Ready("$5.00".into()));
        v.take(Err(crate::exit::tag(
            1,
            "AnyRouter is busy right now (HTTP 503).",
        )));
        // WHY: replacing the value with "unavailable" hid a balance the user
        // had just seen; the older figure is still the best answer.
        assert_eq!(
            v.remote(),
            Remote::Stale(
                "$5.00".into(),
                "AnyRouter is busy right now (HTTP 503).".into()
            )
        );
        assert!(v.fresh().is_none());
        v.take(Ok("$6.00".into()));
        assert_eq!(v.remote(), Remote::Ready("$6.00".into()));
    }
}

/// Refresh the lookups on a background thread, and return the cache's
/// generation the launcher has now seen. The thread starts from what the
/// cache holds, so a failed refresh keeps the last good value. `forget`
/// drops that first, for a different account. The answer is kept only if no
/// newer lookup, and no other account, has taken the cache since: a slow
/// answer for the account the user left must not show as the new one's.
/// When it learns who the account is, it saves that for `profile` beside
/// `config`. Each answer rings `wake`, so the screen shows it at once.
#[cfg(feature = "native")]
pub(crate) fn kick_credits_refresh(
    cache: &std::sync::Arc<std::sync::Mutex<CreditsCache>>,
    base: String,
    key: Option<String>,
    remember: (PathBuf, String),
    forget: bool,
    wake: crate::launcher::Wake,
) -> u64 {
    let key = key.filter(|s| !s.is_empty());
    let owner = key
        .as_deref()
        .map_or_else(String::new, |k| crate::identity::entry(&remember.1, k));
    let Ok(mut slot) = cache.lock() else { return 0 };
    let ask = slot.begin(&owner, forget);
    let mut tmp = slot.clone();
    drop(slot);
    let seen = tmp.gen;
    // No key, nothing to ask; the call still retires any lookup in flight.
    let Some(key) = key else { return seen };
    let cache = cache.clone();
    let running = LookupRunning::start();
    let _ = std::thread::Builder::new()
        .name("anyr-credits".into())
        .spawn(move || {
            let _running = running;
            // The key's name changes only with the key, so ask once per key.
            let (config, profile) = &remember;
            let want_key_name = crate::identity::Store::read(config)
                .get(profile, Some(&key))
                .is_none_or(|id| id.key_name.is_none());
            // Save who the account is first, then let the screen read it.
            let mut publish = |c: &CreditsCache| {
                if let Some(me) = c.me.fresh() {
                    let id = crate::identity::Identity {
                        email: me.email.clone().filter(|s| !s.is_empty()),
                        username: me.username.clone().filter(|s| !s.is_empty()),
                        key_name: c.key.fresh().and_then(|k| k.name.clone()),
                    };
                    crate::identity::remember(config, profile, &key, &id);
                }
                // Only the lookup that still owns the cache may fill it.
                if let Ok(mut slot) = cache.lock() {
                    if slot.owner == owner && slot.ask == ask {
                        *slot = c.clone();
                    }
                }
                wake.ring();
            };
            tmp.refresh(&base, Some(&key), want_key_name, &mut publish);
            publish(&tmp);
        });
    seen
}

pub(crate) fn should_open_launcher(raw: &[String], interactive: bool, dump: bool) -> bool {
    raw.is_empty() && (interactive || dump)
}

#[cfg(test)]
mod tests {
    use super::should_open_launcher;

    #[test]
    fn persist_tool_command_skips_bare_builtin() {
        assert!(!crate::install::should_persist_command("claude", "claude"));
        assert!(crate::install::should_persist_command(
            "/opt/claude",
            "claude"
        ));
    }

    #[test]
    fn bare_tty_opens_launcher_not_help() {
        assert!(should_open_launcher(&[], true, false));
        assert!(!should_open_launcher(&[], false, false));
        assert!(should_open_launcher(&[], false, true));
        assert!(!should_open_launcher(&["help".into()], true, false));
        assert!(!should_open_launcher(&["--help".into()], true, false));
        assert!(!should_open_launcher(&["config".into()], true, false));
    }

    #[test]
    fn completion_table_matches_dispatch() {
        // WHY: completion is generated from COMMANDS; a command added to
        // dispatch but not the table would silently never complete.
        use super::{cmd_kind, CmdKind, COMMANDS};
        for (name, _) in COMMANDS {
            assert!(
                *name == "help" || cmd_kind(name).is_some(),
                "{name} is not dispatchable"
            );
        }
        let implemented = [
            "login",
            "logout",
            "whoami",
            "claude",
            "codex",
            "grok",
            "opencode",
            "pi",
            "pool",
            "api",
            "publish",
            "apps",
            "decision",
            "models",
            "usage",
            "keys",
            "byok",
            "account",
            "auth",
            "config",
            "menu",
            "onboard",
            "relay",
            "upgrade",
            "completion",
            "commands",
        ];
        for name in implemented {
            assert_eq!(cmd_kind(name), Some(CmdKind::Implemented), "{name}");
            assert!(
                COMMANDS.iter().any(|(n, _)| *n == name),
                "{name} missing from COMMANDS"
            );
        }
    }

    #[test]
    fn typo_suggests_nearest_command() {
        assert_eq!(super::suggest_command("cluade"), Some("claude"));
        assert_eq!(super::suggest_command("logn"), Some("login"));
        assert_eq!(super::suggest_command("comp"), Some("completion"));
        assert_eq!(super::suggest_command("zzzzzz"), None);
    }
}
