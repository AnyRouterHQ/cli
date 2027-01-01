//! The command tree as data: `anyr commands --json` / `anyr help --json`, and
//! the agent guide behind `anyr help agents`.
//!
//! Built from `dispatch::COMMANDS` (names and summaries), `canonical_command`
//! (aliases) and `allowed_flags` (flags), so it cannot drift from what the
//! parser accepts. Subcommands and groups live here; a test checks every
//! subcommand against the command's own `--help`.

use serde_json::{json, Value};

use crate::cmd::dispatch::{allowed_flags, COMMANDS};

/// `canonical_command` plus the aliases only this map folds in (`status`, `setup`).
fn canonical_command(name: &str) -> &str {
    match name {
        "status" => "whoami",
        "setup" => "login",
        other => crate::cmd::dispatch::canonical_command(other),
    }
}

/// Bumped only on a breaking change to the shape below. Fields may be added.
pub const SCHEMA: &str = "anyr.commands/v1";

/// The everyday commands the short `anyr --help` shows, in order.
pub const EVERYDAY: &[&str] = &[
    "login", "chat", "models", "claude", "relay", "artifact", "usage",
];

/// Flags every command accepts.
pub const GLOBAL_FLAGS: &[(&str, &str)] = &[
    (
        "json",
        "{ok,data} on stdout where the command has a JSON form; errors as {ok:false,error} on stdout, text on stderr",
    ),
    ("quiet", "No update notices or background update check"),
    ("help", "Help for this command"),
];

pub const ENV: &[(&str, &str)] = &[
    (
        "ANYROUTER_API_KEY",
        "Inference key (sk-ar-v1-…); wins over the saved login",
    ),
    (
        "ANYROUTER_MANAGEMENT_KEY",
        "Management key (ak_…) for presets, byok, keys rotate, stats and device removal",
    ),
    ("ANYROUTER_PROFILE", "Use another saved account"),
    ("ANYR_OUTPUT", "json: same as --json on every command"),
    ("ANYR_QUIET", "1: same as --quiet"),
    ("NO_COLOR", "Plain text, no ANSI colour"),
];

pub fn group(canonical: &str) -> &'static str {
    match canonical {
        "login" | "logout" | "auth" | "whoami" | "account" => "auth",
        "chat" | "models" | "embed" | "extract" | "eval" | "decision" | "task" | "delegate"
        | "prompt" => "chat",
        // acp and t3 speak AnyRouter. sandbox does not: privacy mode blocks
        // anyrouter.dev, so it must not sit under Launch (the live smoke
        // dry-runs every Launch row as an AnyRouter launcher). This arm is
        // before the agent-id catch-all so a future agent cannot swallow it.
        "agents" | "acp" | "t3" => "launch",
        "sandbox" => "sandbox",
        c if crate::agents::IDS.contains(&c) => "launch",
        "relay" | "machine" => "relay",
        "artifact" | "publish" | "apps" => "publish",
        "usage" | "credits" | "stats" | "keys" | "byok" | "presets" | "logs" | "generation"
        | "transactions" | "mcp" | "api" => "account",
        _ => "setup",
    }
}

/// Group titles, in the order `anyr help --all` prints them.
/// Titles are plain words: `help --all` prints them in capitals as headings.
pub const GROUPS: &[(&str, &str)] = &[
    ("auth", "Sign in"),
    ("chat", "Chat and models"),
    ("launch", "Launch"),
    ("sandbox", "Sandbox"),
    ("relay", "Relay"),
    ("publish", "Publish"),
    ("account", "Account"),
    ("setup", "Setup and help"),
];

pub fn subcommands(canonical: &str) -> &'static [&'static str] {
    match canonical {
        "auth" => &[
            "login", "logout", "status", "switch", "token", "list", "add", "rename", "remove",
        ],
        "account" => &["list", "use", "add", "rename", "remove"],
        "agents" => &["list", "get", "show", "set", "unset", "install"],
        "models" => &["list", "show", "use"],
        "keys" => &[
            "list", "create", "set", "unset", "show", "update", "audit", "rotate", "revoke",
        ],
        "byok" => &["list", "add", "rm", "test", "providers"],
        "presets" => &["list", "show", "create", "edit", "rm"],
        "prompt" => crate::cmd::prompt::SUBCOMMANDS,
        "mcp" => &["tools", "call", "url", "add", "connections"],
        "logs" => &["sessions"],
        "credits" => &["balance", "history"],
        "stats" => crate::cmd::stats::SUBCOMMANDS,
        "config" => &["get", "set", "unset", "path", "edit", "open", "use"],
        "relay" => &[
            "start", "stop", "status", "logs", "models", "devices", "pool", "pair", "rename",
            "unpair", "doctor",
        ],
        "machine" => &[
            "status", "allow", "deny", "pair", "unpair", "start", "sessions", "output", "send",
            "stop", "share", "unshare",
        ],
        "artifact" => &["publish", "ls", "rm", "visibility", "data", "connection"],
        "apps" => &["schema", "ls", "rm", "visibility"],
        "pool" => crate::cmd::pool::SUBCOMMANDS,
        "api" => &[
            "me",
            "credits",
            "keys",
            "logs",
            "presets",
            "aliases",
            "models",
            "providers",
            "dashboard",
            "hubs",
            "connections",
        ],
        "onboard" => &["impl", "plan", "fix", "deploy", "cp"],
        "completion" => crate::completion::SHELLS,
        "telemetry" => &["status", "on", "off", "reset"],
        #[cfg(feature = "native")]
        "sandbox" => crate::sandbox::cli::SUBCOMMANDS,
        _ => &[],
    }
}

/// Does `--json` print JSON on stdout (not only JSON errors)?
pub fn has_json_output(canonical: &str) -> bool {
    if crate::agents::IDS.contains(&canonical) && canonical != "pool" {
        return false;
    }
    matches!(canonical, "commands" | "help" | "schema")
        || allowed_flags(canonical).is_some_and(|f| f.contains(&"json"))
}

/// Canonical commands in `COMMANDS` order (aliases folded in).
pub fn canonical_names() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::new();
    for (name, _) in COMMANDS {
        if canonical_command(name) == *name && !out.contains(name) {
            out.push(name);
        }
    }
    out
}

pub fn summary(name: &str) -> &'static str {
    COMMANDS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, s)| *s)
        .unwrap_or("")
}

pub fn aliases(canonical: &str) -> Vec<&'static str> {
    COMMANDS
        .iter()
        .map(|(n, _)| *n)
        .filter(|n| *n != canonical && canonical_command(n) == canonical)
        .collect()
}

fn flags(canonical: &str) -> Vec<&'static str> {
    let mut f: Vec<&'static str> = allowed_flags(canonical)
        .map(<[_]>::to_vec)
        .unwrap_or_default();
    f.retain(|x| !matches!(*x, "json" | "quiet" | "help" | "dump-tui"));
    crate::sort::sort(&mut f);
    f
}

/// `anyr impl|plan|fix|deploy|cp` are shortcuts for `anyr onboard <mode>`;
/// `help --all` lists them once, under `onboard`.
pub fn is_shortcut(canonical: &str) -> bool {
    subcommands("onboard").contains(&canonical)
}

/// Commands that print their help when run with no subcommand.
pub fn bare_is_help(canonical: &str) -> bool {
    matches!(canonical, "api" | "apps" | "auth" | "prompt")
}

/// One command's entry, as in `commands --json` (`--help --json` prints it).
pub fn command_entry(name: &str) -> Option<Value> {
    let name = canonical_names()
        .into_iter()
        .find(|n| *n == canonical_command(name))?;
    Some(json!({
        "name": name,
        "summary": summary(name),
        "group": group(name),
        "everyday": EVERYDAY.contains(&name),
        "aliases": aliases(name),
        "subcommands": subcommands(name),
        "flags": flags(name),
        "json": has_json_output(name),
    }))
}

/// The whole command tree, one JSON document.
pub fn tree() -> Value {
    let commands: Vec<Value> = canonical_names()
        .into_iter()
        .filter_map(command_entry)
        .collect();
    json!({
        "schema": SCHEMA,
        "version": crate::VERSION,
        "bin": crate::help::invoked_bin(),
        "usage": format!("{} <command> [subcommand] [args] [--flags]", crate::help::invoked_bin()),
        "global_flags": GLOBAL_FLAGS.iter().map(|(n, d)| json!({"name": n, "summary": d})).collect::<Vec<_>>(),
        "env": ENV.iter().map(|(n, d)| json!({"name": n, "summary": d})).collect::<Vec<_>>(),
        "exit_codes": crate::exit::CODES.iter().map(|(c, n, d)| json!({"code": c, "name": n, "meaning": d})).collect::<Vec<_>>(),
        "groups": GROUPS.iter().map(|(id, title)| json!({"id": id, "title": title})).collect::<Vec<_>>(),
        "commands": commands,
    })
}

pub fn tree_json() -> String {
    serde_json::to_string_pretty(&tree()).unwrap_or_else(|_| "{}".into())
}

/// `anyr schema`: the typed command map. Bumped only on a breaking change to
/// its shape; fields may be added.
pub const SCHEMA_V2: &str = "anyr.schema/v2";

/// The credential a command path sends: none, an inference key (`sk-ar-v1-…`)
/// or a management key (`ak_…`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Auth {
    None,
    Sk,
    Ak,
}

/// What a command path needs and does. A subcommand without a row inherits
/// its command's row.
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub path: &'static str,
    pub auth: Auth,
    pub network: bool,
    pub mutating: bool,
    /// Asks before acting; off a terminal it needs `--yes` (else exit 2).
    pub confirms: bool,
    pub args: &'static [&'static str],
}

/// Runs on this machine only and changes nothing.
const fn local(path: &'static str, args: &'static [&'static str]) -> Spec {
    Spec {
        path,
        auth: Auth::None,
        network: false,
        mutating: false,
        confirms: false,
        args,
    }
}

/// Changes local state (config, agent settings) without a request.
const fn edit(path: &'static str, args: &'static [&'static str]) -> Spec {
    Spec {
        mutating: true,
        ..local(path, args)
    }
}

/// Reads from the API.
const fn read(path: &'static str, auth: Auth, args: &'static [&'static str]) -> Spec {
    Spec {
        path,
        auth,
        network: true,
        mutating: false,
        confirms: false,
        args,
    }
}

/// Creates or changes something through the API.
const fn write(path: &'static str, auth: Auth, args: &'static [&'static str]) -> Spec {
    Spec {
        mutating: true,
        ..read(path, auth, args)
    }
}

/// A `write` that asks first (delete, revoke, publish publicly, spend).
const fn guarded(path: &'static str, auth: Auth, args: &'static [&'static str]) -> Spec {
    Spec {
        confirms: true,
        ..write(path, auth, args)
    }
}

use Auth::{Ak, Sk};

/// One row per command (launchers share one, below) and per subcommand that
/// differs from its command. A test requires a row for every command.
pub const SPECS: &[Spec] = &[
    write("login", Auth::None, &[]),
    edit("logout", &[]),
    read("whoami", Sk, &[]),
    read("api", Sk, &["<resource|METHOD>", "[verb|path]", "[id]"]),
    guarded("api keys", Sk, &["[verb]", "[id]"]),
    guarded("api presets", Ak, &["[verb]", "[slug]"]),
    guarded("publish", Sk, &["<app>", "[file|-]"]),
    read("apps", Sk, &[]),
    read("apps schema", Sk, &["<app>"]),
    read("apps ls", Sk, &["<app>"]),
    guarded("apps rm", Sk, &["<app>", "<id>"]),
    write("apps visibility", Sk, &["<app>", "<id>", "<visibility>"]),
    read("decision", Sk, &[]),
    read("models", Auth::None, &[]),
    read("models show", Auth::None, &["<model>"]),
    edit("models use", &["<model>"]),
    read("usage", Sk, &[]),
    read("logs", Sk, &[]),
    read("generation", Sk, &["<id>"]),
    read("presets", Ak, &[]),
    read("presets show", Ak, &["<slug>"]),
    write("presets create", Ak, &["<slug>"]),
    write("presets edit", Ak, &["<slug>"]),
    guarded("presets rm", Ak, &["<slug>"]),
    read("prompt", Auth::None, &["<subcommand>"]),
    read("prompt list", Auth::None, &[]),
    read("prompt trending", Auth::None, &[]),
    read("prompt search", Auth::None, &["<words>"]),
    read("prompt get", Auth::None, &["<slug>"]),
    write("prompt vote", Sk, &["<slug>", "up|down"]),
    write("prompt comment", Sk, &["<slug>", "[text|-]"]),
    write("prompt review", Sk, &["<slug>", "[text|-]"]),
    read("mcp", Sk, &[]),
    read("mcp tools", Sk, &["[query]"]),
    guarded("mcp call", Sk, &["<tool>", "[json|-|@file]"]),
    local("mcp url", &[]),
    edit("mcp add", &["<agent>"]),
    read("transactions", Sk, &[]),
    read("credits", Sk, &["[balance|history]"]),
    read("stats", Ak, &["[report]"]),
    read("stats models", Auth::None, &[]),
    read("stats burn", Auth::None, &[]),
    read("chat", Sk, &["[prompt|-]"]),
    read("embed", Sk, &["[text…]"]),
    read("extract", Sk, &["<path>…"]),
    read("eval", Sk, &["[prompt]"]),
    guarded("task", Sk, &["<request>"]),
    write("delegate", Sk, &["<task>"]),
    read("acp", Sk, &["[agent]"]),
    write("t3", Sk, &[]),
    read("keys", Sk, &[]),
    write("keys create", Sk, &["[name]"]),
    write("keys set", Sk, &["<agent>"]),
    edit("keys unset", &["<agent>"]),
    read("keys show", Sk, &["<last4|id|hash>"]),
    write("keys update", Sk, &["<last4|id|hash>"]),
    guarded("keys rotate", Ak, &["<last4|id|hash>"]),
    guarded("keys revoke", Sk, &["<last4|id|hash>"]),
    read("byok", Ak, &[]),
    guarded("byok add", Ak, &["<provider>"]),
    guarded("byok rm", Ak, &["<provider>"]),
    read("byok test", Ak, &["[provider]"]),
    read("artifact", Sk, &[]),
    guarded("artifact publish", Sk, &["<file|dir>"]),
    guarded("artifact rm", Sk, &["<id>"]),
    guarded("artifact visibility", Sk, &["<id>", "<visibility>"]),
    guarded("artifact data", Sk, &["<id>"]),
    write(
        "artifact connection",
        Ak,
        &["tools", "<connection>", "<tool>"],
    ),
    local("account", &[]),
    edit("account use", &["<name>"]),
    write("account add", Auth::None, &["[name]"]),
    edit("account rename", &["<old>", "<new>"]),
    edit("account remove", &["<name>"]),
    local("agents", &[]),
    local("agents list", &[]),
    local("agents get", &["<agent>"]),
    edit("agents set", &["<agent>"]),
    edit("agents unset", &["<agent>"]),
    // Runs the agent's installer; off a terminal it needs `--yes`.
    Spec {
        network: true,
        mutating: true,
        confirms: true,
        ..local("agents install", &["<agent>"])
    },
    local("auth", &[]),
    write("auth login", Auth::None, &[]),
    edit("auth logout", &[]),
    read("auth status", Sk, &[]),
    edit("auth switch", &["[name]"]),
    local("auth list", &[]),
    write("auth add", Auth::None, &["[name]"]),
    edit("auth rename", &["<old>", "<new>"]),
    edit("auth remove", &["<name>"]),
    local("config", &[]),
    edit("config edit", &[]),
    local("config open", &[]),
    edit("config use", &["<name>"]),
    local("menu", &[]),
    local("onboard", &[]),
    local("impl", &[]),
    local("plan", &[]),
    local("fix", &[]),
    local("deploy", &[]),
    local("cp", &[]),
    local("machine", &[]),
    local("machine status", &[]),
    edit("machine allow", &["<name>", "<path>", "<agent>..."]),
    edit("machine deny", &["<name>"]),
    write("machine pair", Ak, &["[name]"]),
    write("machine unpair", Ak, &[]),
    read("machine start", Auth::None, &[]),
    local("machine sessions", &[]),
    local("machine output", &["<session>"]),
    local("machine send", &["<session>", "<text>"]),
    local("machine stop", &["<session>"]),
    edit("machine share", &["<fx session>"]),
    edit("machine unshare", &["<fx session>"]),
    read("relay", Sk, &[]),
    write("relay start", Sk, &[]),
    edit("relay stop", &[]),
    local("relay status", &[]),
    local("relay logs", &[]),
    local("relay models", &[]),
    guarded("relay devices", Sk, &["[ls|rename|pool|rm]", "[id]"]),
    write("relay pool", Sk, &["[on|off]"]),
    write("relay pair", Sk, &[]),
    write("relay rename", Sk, &["<name>"]),
    guarded("relay unpair", Sk, &[]),
    read("pool stats", Auth::None, &[]),
    read("pool providers", Auth::None, &[]),
    read("pool free", Auth::None, &[]),
    read("pool relay", Auth::None, &[]),
    write("upgrade", Auth::None, &[]),
    local("completion", &["<shell>"]),
    local("commands", &[]),
    local("schema", &["[command…]"]),
    Spec {
        network: true,
        ..local("sandbox", &[])
    },
    guarded("sandbox up", Auth::None, &[]),
    write("sandbox attach", Auth::None, &["<id>"]),
    write("sandbox pull", Auth::None, &["<id>"]),
    write("sandbox down", Auth::None, &["<id>"]),
    read("sandbox ls", Auth::None, &[]),
    local("telemetry", &[]),
    local("telemetry status", &[]),
    edit("telemetry on", &[]),
    edit("telemetry off", &[]),
    edit("telemetry reset", &[]),
    // Prints locally; `--file` posts through gh and asks first.
    Spec {
        confirms: true,
        ..local("report", &[])
    },
    local("help", &["[topic]"]),
];

/// Every launcher (`anyr claude`, …) without a row of its own. A headless
/// run (`-p`) asks before spending, so it can exit 2.
const LAUNCH: Spec = Spec {
    confirms: true,
    ..read("", Sk, &["[agent args…]"])
};

/// Value flags whose value is a whole number.
const INT_FLAGS: &[&str] = &[
    "limit",
    "page",
    "rating",
    "days",
    "timeout",
    "lines",
    "max-concurrency",
    "max-tokens",
    "concurrency",
    "dimensions",
];

/// The fixed choices of a value flag; `None` = any string.
fn flag_enum(command: &str, flag: &str) -> Option<&'static [&'static str]> {
    match (command, flag) {
        (_, "effort") => Some(crate::spawn::REASONING_LEVELS),
        ("upgrade", "channel") => Some(&["stable", "beta"]),
        ("publish", "visibility") => Some(crate::publish::VISIBILITIES),
        ("artifact", "visibility") => Some(&crate::artifact::VISIBILITIES),
        ("artifact", "data-mode") => Some(&crate::artifact::DATA_MODES),
        ("prompt", "sort") => Some(crate::cmd::prompt::SORTS),
        ("prompt", "category") => Some(crate::cmd::prompt::CATEGORIES),
        ("stats", "range") => Some(&["3m", "12m", "all"]),
        _ => None,
    }
}

/// The env var that sets a flag when the flag is absent.
fn flag_env(flag: &str) -> Option<&'static str> {
    match flag {
        "key" => Some("ANYROUTER_API_KEY"),
        "profile" => Some("ANYROUTER_PROFILE"),
        "json" => Some("ANYR_OUTPUT"),
        "quiet" => Some("ANYR_QUIET"),
        _ => None,
    }
}

/// `{name, type, required, enum?, env?}` for one flag of `command` on
/// `path` (`agents unset` takes `--model` as a switch). Bool or value comes
/// from the parser itself (`parse::takes_value`).
fn typed_flag(command: &str, path: &str, flag: &str) -> Value {
    let choices = flag_enum(command, flag);
    let kind = if !crate::parse::takes_value(path, flag) {
        "bool"
    } else if choices.is_some() {
        "enum"
    } else if INT_FLAGS.contains(&flag) {
        "int"
    } else {
        "string"
    };
    let mut f = json!({ "name": flag, "type": kind, "required": false });
    if let Some(choices) = choices {
        f["enum"] = json!(choices);
    }
    if let Some(env) = flag_env(flag).filter(|_| kind != "bool" || flag != "key") {
        f["env"] = json!(env);
    }
    f
}

/// The row for `path` (`keys create`), falling back to its command's row.
/// A subcommand inherits what its command needs and does, not its args.
pub fn spec(path: &str) -> Spec {
    if let Some(row) = SPECS.iter().find(|s| s.path == path) {
        return *row;
    }
    let (command, sub) = path.split_once(' ').unwrap_or((path, ""));
    let row = SPECS
        .iter()
        .find(|s| s.path == command)
        .copied()
        .unwrap_or(LAUNCH);
    if sub.is_empty() {
        row
    } else {
        Spec { args: &[], ..row }
    }
}

/// Exit codes a path can return, from what it does.
fn exits(command: &str, s: &Spec) -> Vec<i32> {
    use crate::exit::*;
    let mut codes = vec![OK, ERROR, USAGE];
    if s.network {
        codes.extend([NOT_FOUND, RATE_LIMITED, NETWORK]);
    }
    if s.auth != Auth::None {
        codes.extend([AUTH, PAYMENT_REQUIRED]);
    }
    if s.confirms {
        codes.push(CONFIRM_REQUIRED);
    }
    if crate::agents::IDS.contains(&command) {
        codes.push(BYOK_REQUIRED);
    }
    if crate::agents::IDS.contains(&command) || matches!(command, "acp" | "t3") {
        codes.push(AGENT_NOT_INSTALLED);
    }
    let mut codes: Vec<i32> = codes.into_iter().map(number).collect();
    crate::sort::sort(&mut codes);
    codes.dedup();
    codes
}

fn auth_name(a: Auth) -> &'static str {
    match a {
        Auth::None => "none",
        Auth::Sk => "sk",
        Auth::Ak => "ak",
    }
}

/// Mutating paths that are safe to repeat: the same call leaves the same
/// state. Every read is idempotent.
const IDEMPOTENT: &[&str] = &[
    "logout",
    "models use",
    "keys set",
    "keys unset",
    "keys update",
    "mcp add",
    "artifact visibility",
    "artifact data",
    "artifact connection",
    "apps visibility",
    "account use",
    "auth logout",
    "auth switch",
    "config use",
    "agents set",
    "agents unset",
    "agents install",
    "t3",
    "telemetry on",
    "telemetry off",
    "relay stop",
    "relay pool",
];

/// `{ "$defs", "commands": {path: schema}, "passthrough": [path] }` from
/// `assets/schema/outputs.json`: the `--json` stdout shape of each path
/// whose JSON anyr builds itself.
fn outputs() -> Value {
    serde_json::from_str(&crate::help::doc("outputs")).unwrap_or_default()
}

/// `schema` with the shared `$defs` it reaches, so one entry validates on
/// its own (refs resolve against the entry's root).
fn with_defs(schema: &Value, defs: &Value) -> Value {
    let mut used = serde_json::Map::new();
    add_refs(schema, defs, &mut used);
    let mut out = schema.clone();
    if !used.is_empty() {
        out["$defs"] = Value::Object(used);
    }
    out
}

/// Add to `used` every definition `v` refers to, and what those refer to.
fn add_refs(v: &Value, defs: &Value, used: &mut serde_json::Map<String, Value>) {
    match v {
        Value::String(s) => {
            let Some(name) = s.strip_prefix("#/$defs/") else {
                return;
            };
            if let Some(def) = defs.get(name).filter(|_| !used.contains_key(name)) {
                used.insert(name.to_string(), def.clone());
                add_refs(def, defs, used);
            }
        }
        Value::Array(items) => items.iter().for_each(|v| add_refs(v, defs, used)),
        Value::Object(map) => map.values().for_each(|v| add_refs(v, defs, used)),
        _ => {}
    }
}

/// One `anyr schema` entry: a command (`keys`) or a subcommand (`keys create`).
fn schema_entry(command: &'static str, sub: Option<&'static str>, out: &Value) -> Value {
    let path = match sub {
        Some(sub) => format!("{command} {sub}"),
        None => command.to_string(),
    };
    let s = spec(&path);
    let summary = match sub {
        None => summary(command),
        Some(sub) => crate::completion::subcommands(command)
            .iter()
            .find(|(n, _)| *n == sub)
            .map(|(_, d)| *d)
            .unwrap_or(""),
    };
    let mut e = json!({
        "name": path,
        "summary": summary,
        "aliases": if sub.is_none() { aliases(command) } else { Vec::new() },
        "subcommands": if sub.is_none() { subcommands(command) } else { &[] },
        "args": s.args,
        "auth": auth_name(s.auth),
        "mutating": s.mutating,
        "idempotent": !s.mutating || IDEMPOTENT.contains(&path.as_str()),
        "json": has_json_output(command),
        "exits": exits(command, &s),
    });
    // Moved in: `json!` deep-copies a `Value` it is given, which made building
    // this map about twice the work.
    e["flags"] = flags(command)
        .iter()
        .map(|f| typed_flag(command, &path, f))
        .collect();
    if let Some(schema) = out["commands"].get(&path) {
        e["output"] = with_defs(schema, &out["$defs"]);
    } else if out["passthrough"]
        .as_array()
        .is_some_and(|a| a.iter().any(|p| *p == path.as_str()))
    {
        e["output_passthrough"] = json!(true);
    }
    e
}

/// The value-tree form of the whole map. Release `anyr schema` prints
/// [`schema_compact`] instead; this stays so a test can prove the two match.
#[cfg(test)]
fn schema_entries() -> Vec<Value> {
    let outputs = outputs();
    let mut out = Vec::new();
    for name in canonical_names() {
        out.push(schema_entry(name, None, &outputs));
        for sub in subcommands(name) {
            out.push(schema_entry(name, Some(sub), &outputs));
        }
    }
    out
}

#[cfg(test)]
fn schema_tree() -> Value {
    let global: Vec<Value> = GLOBAL_FLAGS
        .iter()
        .map(|(n, d)| {
            let mut f = typed_flag("", "", n);
            f["summary"] = json!(d);
            f
        })
        .collect();
    let mut all = json!({
        "schema": SCHEMA_V2,
        "version": crate::VERSION,
        "bin": crate::help::invoked_bin(),
        "exit_codes": crate::exit::CODES.iter().map(|(c, n, d)| json!({"code": c, "name": n, "meaning": d})).collect::<Vec<_>>(),
    });
    all["global_flags"] = Value::Array(global);
    all["commands"] = Value::Array(schema_entries());
    all
}

/// `anyr schema [command [subcommand]]`: the whole map, or one entry. An
/// unknown path is a not-found error (exit 1, code not_found).
pub fn schema(path: &[String]) -> Result<Value, String> {
    let Some(first) = path.first() else {
        // Same bytes as the value tree, parsed back for callers that want a
        // `Value`. The command itself prints [`schema_compact`] and skips this.
        return serde_json::from_str(&schema_compact())
            .map_err(|e| format!("could not build the command schema: {e}"));
    };
    let unknown = || {
        crate::exit::tag(
            crate::exit::NOT_FOUND,
            format!(
                "No command \"{}\". Run: {} schema",
                path.join(" "),
                crate::help::invoked_bin()
            ),
        )
    };
    let command = canonical_names()
        .into_iter()
        .find(|n| *n == canonical_command(first))
        .ok_or_else(unknown)?;
    let sub = match path.get(1..).unwrap_or_default() {
        [] => None,
        [sub] => Some(
            subcommands(command)
                .iter()
                .copied()
                .find(|s| s == sub)
                .ok_or_else(unknown)?,
        ),
        _ => return Err(unknown()),
    };
    let mut entry = schema_entry(command, sub, &outputs());
    entry["schema"] = json!(SCHEMA_V2);
    Ok(entry)
}

/// Compact JSON for `anyr schema` with no path. Same bytes as
/// `serde_json::to_string` of the value tree (object keys sorted, no spaces).
/// Writing it directly skips the tree of small maps that dominated this command.
pub fn schema_compact() -> String {
    let outputs = outputs();
    let mut buf = String::new();
    buf.reserve(192 * 1024);
    buf.push('{');
    let mut top = Comma(false);
    top.field(&mut buf, "bin");
    push_escaped(&mut buf, &crate::help::invoked_bin());
    top.field(&mut buf, "commands");
    push_commands(&mut buf, &outputs);
    top.field(&mut buf, "exit_codes");
    push_exit_codes(&mut buf);
    top.field(&mut buf, "global_flags");
    push_global_flags(&mut buf);
    top.field(&mut buf, "schema");
    push_escaped(&mut buf, SCHEMA_V2);
    top.field(&mut buf, "version");
    push_escaped(&mut buf, crate::VERSION);
    buf.push('}');
    buf
}

/// True after the first field, so the next one gets a comma.
struct Comma(bool);

impl Comma {
    fn field(&mut self, buf: &mut String, key: &str) {
        if self.0 {
            buf.push(',');
        }
        self.0 = true;
        buf.push('"');
        buf.push_str(key);
        buf.push_str("\":");
    }
}

/// A JSON string, escaped the way `serde_json` escapes it.
fn push_escaped(buf: &mut String, s: &str) {
    buf.push('"');
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if c < 0x20 || c == b'"' || c == b'\\' {
            match c {
                b'"' => buf.push_str("\\\""),
                b'\\' => buf.push_str("\\\\"),
                0x08 => buf.push_str("\\b"),
                0x09 => buf.push_str("\\t"),
                0x0A => buf.push_str("\\n"),
                0x0C => buf.push_str("\\f"),
                0x0D => buf.push_str("\\r"),
                _ => {
                    use std::fmt::Write;
                    let _ = write!(buf, "\\u{c:04x}");
                }
            }
            i += 1;
        } else {
            let start = i;
            i += 1;
            while i < bytes.len() && bytes[i] >= 0x20 && bytes[i] != b'"' && bytes[i] != b'\\' {
                i += 1;
            }
            buf.push_str(std::str::from_utf8(&bytes[start..i]).expect("schema text is utf-8"));
        }
    }
    buf.push('"');
}

fn push_str_array(buf: &mut String, items: &[&str]) {
    buf.push('[');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            buf.push(',');
        }
        push_escaped(buf, item);
    }
    buf.push(']');
}

fn push_i32_array(buf: &mut String, items: &[i32]) {
    use std::fmt::Write;
    buf.push('[');
    for (i, n) in items.iter().enumerate() {
        if i > 0 {
            buf.push(',');
        }
        let _ = write!(buf, "{n}");
    }
    buf.push(']');
}

/// One flag object. Keys are written in sorted order, and absent optionals are
/// left out, matching a `serde_json` map.
fn push_flag(buf: &mut String, command: &str, path: &str, flag: &str, summary: Option<&str>) {
    let choices = flag_enum(command, flag);
    let kind = if !crate::parse::takes_value(path, flag) {
        "bool"
    } else if choices.is_some() {
        "enum"
    } else if INT_FLAGS.contains(&flag) {
        "int"
    } else {
        "string"
    };
    let env = flag_env(flag).filter(|_| kind != "bool" || flag != "key");
    buf.push('{');
    let mut c = Comma(false);
    if let Some(choices) = choices {
        c.field(buf, "enum");
        push_str_array(buf, choices);
    }
    if let Some(env) = env {
        c.field(buf, "env");
        push_escaped(buf, env);
    }
    c.field(buf, "name");
    push_escaped(buf, flag);
    c.field(buf, "required");
    buf.push_str("false");
    if let Some(summary) = summary {
        c.field(buf, "summary");
        push_escaped(buf, summary);
    }
    c.field(buf, "type");
    push_escaped(buf, kind);
    buf.push('}');
}

fn push_commands(buf: &mut String, outputs: &Value) {
    buf.push('[');
    let mut first = true;
    for name in canonical_names() {
        if !first {
            buf.push(',');
        }
        first = false;
        push_entry(buf, name, None, outputs);
        for sub in subcommands(name) {
            buf.push(',');
            push_entry(buf, name, Some(sub), outputs);
        }
    }
    buf.push(']');
}

fn push_entry(buf: &mut String, command: &'static str, sub: Option<&'static str>, outputs: &Value) {
    let path = match sub {
        Some(sub) => format!("{command} {sub}"),
        None => command.to_string(),
    };
    let s = spec(&path);
    let summary = match sub {
        None => summary(command),
        Some(sub) => crate::completion::subcommands(command)
            .iter()
            .find(|(n, _)| *n == sub)
            .map(|(_, d)| *d)
            .unwrap_or(""),
    };
    let alias_list: Vec<&str> = if sub.is_none() {
        aliases(command)
    } else {
        Vec::new()
    };
    let subs: &[&str] = if sub.is_none() {
        subcommands(command)
    } else {
        &[]
    };
    let flag_names = flags(command);
    let idempotent = !s.mutating || IDEMPOTENT.contains(&path.as_str());
    let json_out = has_json_output(command);
    let exit_codes = exits(command, &s);
    let output = outputs["commands"]
        .get(&path)
        .map(|schema| with_defs(schema, &outputs["$defs"]));
    let passthrough = output.is_none()
        && outputs["passthrough"]
            .as_array()
            .is_some_and(|a| a.iter().any(|p| *p == path.as_str()));
    buf.push('{');
    let mut c = Comma(false);
    c.field(buf, "aliases");
    push_str_array(buf, &alias_list);
    c.field(buf, "args");
    push_str_array(buf, s.args);
    c.field(buf, "auth");
    push_escaped(buf, auth_name(s.auth));
    c.field(buf, "exits");
    push_i32_array(buf, &exit_codes);
    c.field(buf, "flags");
    buf.push('[');
    for (i, flag) in flag_names.iter().enumerate() {
        if i > 0 {
            buf.push(',');
        }
        push_flag(buf, command, &path, flag, None);
    }
    buf.push(']');
    c.field(buf, "idempotent");
    buf.push_str(if idempotent { "true" } else { "false" });
    c.field(buf, "json");
    buf.push_str(if json_out { "true" } else { "false" });
    c.field(buf, "mutating");
    buf.push_str(if s.mutating { "true" } else { "false" });
    c.field(buf, "name");
    push_escaped(buf, &path);
    if let Some(output) = &output {
        c.field(buf, "output");
        buf.push_str(&serde_json::to_string(output).expect("output schema serializes"));
    }
    if passthrough {
        c.field(buf, "output_passthrough");
        buf.push_str("true");
    }
    c.field(buf, "subcommands");
    push_str_array(buf, subs);
    c.field(buf, "summary");
    push_escaped(buf, summary);
    buf.push('}');
}

fn push_exit_codes(buf: &mut String) {
    use std::fmt::Write;
    buf.push('[');
    for (i, (code, name, meaning)) in crate::exit::CODES.iter().enumerate() {
        if i > 0 {
            buf.push(',');
        }
        buf.push('{');
        let mut c = Comma(false);
        c.field(buf, "code");
        let _ = write!(buf, "{code}");
        c.field(buf, "meaning");
        push_escaped(buf, meaning);
        c.field(buf, "name");
        push_escaped(buf, name);
        buf.push('}');
    }
    buf.push(']');
}

fn push_global_flags(buf: &mut String) {
    buf.push('[');
    for (i, (name, summary)) in GLOBAL_FLAGS.iter().enumerate() {
        if i > 0 {
            buf.push(',');
        }
        push_flag(buf, "", "", name, Some(summary));
    }
    buf.push(']');
}

/// `anyr help agents`: how a coding agent should drive the CLI. Source of
/// truth is `docs/agents.md` in this repo.
pub fn agents_guide() -> String {
    crate::help::doc("agents").replace("anyr ", &format!("{} ", crate::help::invoked_bin()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cmd::dispatch::{cmd_kind, CmdKind};

    #[test]
    fn every_implemented_command_is_in_the_tree() {
        // Drift guard: a command the dispatcher runs but `COMMANDS` omits is
        // invisible to completion, `help --all` and agents.
        let names = canonical_names();
        let implemented = [
            "login",
            "auth",
            "menu",
            "models",
            "config",
            "keys",
            "whoami",
            "logout",
            "account",
            "usage",
            "claude",
            "codex",
            "grok",
            "opencode",
            "pool",
            "pi",
            "upgrade",
            "onboard",
            "relay",
            "decision",
            "commands",
            "api",
            "completion",
            "byok",
            "publish",
            "apps",
            "artifact",
            "chat",
            "logs",
            "transactions",
            "credits",
            "stats",
            "embed",
            "extract",
            "generation",
            "presets",
            "mcp",
            "eval",
            "task",
            "delegate",
            "schema",
            "telemetry",
            "report",
            "sandbox",
        ];
        for c in implemented {
            assert_eq!(cmd_kind(c), Some(CmdKind::Implemented), "{c}");
            assert!(names.contains(&c), "{c} missing from dispatch::COMMANDS");
        }
        for c in names.iter().filter(|c| **c != "help") {
            assert!(cmd_kind(c).is_some(), "{c} in COMMANDS but not dispatched");
        }
    }

    #[test]
    fn every_listed_subcommand_appears_in_that_commands_help() {
        for name in canonical_names() {
            let help = crate::help::command_help(name).unwrap_or_default();
            for sub in subcommands(name) {
                assert!(
                    help.contains(sub),
                    "`{name} {sub}` is in the registry but not in `{name} --help`"
                );
            }
        }
    }

    #[test]
    fn everyday_commands_exist_and_every_group_has_a_title() {
        let names = canonical_names();
        for c in EVERYDAY {
            assert!(names.contains(c), "{c}");
        }
        for name in names {
            let g = group(name);
            assert!(GROUPS.iter().any(|(id, _)| *id == g), "{name} → {g}");
        }
    }

    #[test]
    fn sandbox_is_not_an_agent_launcher() {
        // The live smoke dry-runs every Launch row as `anyr <name> --dry-run
        // --yes --model`. Sandbox traffic does not go through AnyRouter.
        assert_eq!(group("sandbox"), "sandbox");
        assert_eq!(group("acp"), "launch");
        assert_eq!(group("t3"), "launch");
        assert_eq!(group("claude"), "launch");
    }

    #[test]
    fn tree_lists_exit_codes_and_marks_json_commands() {
        let t = tree();
        assert_eq!(t["schema"], SCHEMA);
        let codes: Vec<i64> = t["exit_codes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["code"].as_i64().unwrap())
            .collect();
        assert_eq!(codes, vec![0, 1, 2, 3, 4, 5, 6, 7, 8, 130]);
        let find = |n: &str| {
            t["commands"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == n)
                .cloned()
                .unwrap()
        };
        assert_eq!(find("chat")["json"], true);
        assert_eq!(find("claude")["json"], false);
        assert_eq!(find("models")["aliases"], json!(["model"]));
    }

    fn all_paths() -> Vec<(String, &'static str)> {
        let mut out = Vec::new();
        for name in canonical_names() {
            out.push((name.to_string(), name));
            for sub in subcommands(name) {
                out.push((format!("{name} {sub}"), name));
            }
        }
        out
    }

    #[test]
    fn schema_lists_every_path_with_the_flags_the_parser_accepts() {
        // Drift guard: schema, `commands --json` and the parser read the same
        // tables, so an agent that trusts the schema never sends a flag the
        // parser rejects, or a value to a switch.
        let all = schema(&[]).unwrap();
        let entries = all["commands"].as_array().unwrap();
        for (path, command) in all_paths() {
            let e = entries
                .iter()
                .find(|e| e["name"] == path.as_str())
                .unwrap_or_else(|| panic!("{path}: no schema entry"));
            let names: Vec<&str> = e["flags"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, flags(command), "{path}");
            for f in e["flags"].as_array().unwrap() {
                let name = f["name"].as_str().unwrap();
                let kind = f["type"].as_str().unwrap();
                assert!(
                    matches!(kind, "bool" | "string" | "int" | "enum"),
                    "{path} --{name}: {kind}"
                );
                assert_eq!(
                    kind == "bool",
                    !crate::parse::takes_value(&path, name),
                    "{path} --{name}"
                );
                assert_eq!(kind == "enum", f["enum"].is_array(), "{path} --{name}");
            }
            assert!(e["exits"].as_array().unwrap().contains(&json!(0)), "{path}");
            for code in e["exits"].as_array().unwrap() {
                let code = code.as_i64().unwrap() as i32;
                assert!(
                    crate::exit::CODES.iter().any(|(c, _, _)| *c == code),
                    "{path} lists exit {code}, which is never returned"
                );
            }
        }
        let claude = all["commands"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["name"] == "claude")
            .unwrap();
        assert!(claude["exits"].as_array().unwrap().contains(&json!(7)));
        assert_eq!(all["schema"], SCHEMA_V2);
    }

    #[test]
    fn every_command_has_a_spec_row_and_every_row_names_a_real_path() {
        // A command without a row would inherit the launcher row and claim an
        // `sk` key it never sends.
        let paths: Vec<String> = all_paths().into_iter().map(|(p, _)| p).collect();
        for row in SPECS {
            assert!(
                paths.iter().any(|p| p == row.path),
                "stale row {}",
                row.path
            );
        }
        for name in canonical_names() {
            if !crate::agents::IDS.contains(&name) {
                assert!(SPECS.iter().any(|s| s.path == name), "{name}: no row");
            }
        }
    }

    #[test]
    fn int_and_enum_types_only_mark_value_flags() {
        for name in canonical_names() {
            for f in flags(name) {
                if INT_FLAGS.contains(&f) || flag_enum(name, f).is_some() {
                    assert!(crate::parse::takes_value(name, f), "{name} --{f}");
                }
            }
        }
    }

    #[test]
    fn every_output_schema_names_a_real_path_and_resolves_its_refs() {
        // A schema keyed by a stale path would never be served; a dangling
        // ref would fail every check that uses it.
        let out = outputs();
        let paths: Vec<String> = all_paths().into_iter().map(|(p, _)| p).collect();
        let commands = out["commands"].as_object().expect("outputs.json commands");
        assert!(commands.len() >= 15, "{}", commands.len());
        for path in commands.keys() {
            assert!(paths.contains(path), "stale output schema {path}");
        }
        for r in out.to_string().split("\"#/$defs/").skip(1) {
            let name = r.split('"').next().unwrap_or_default();
            assert!(out["$defs"].get(name).is_some(), "dangling ref {name}");
        }
        for p in out["passthrough"].as_array().unwrap() {
            let p = p.as_str().unwrap();
            assert!(paths.iter().any(|x| x == p), "stale passthrough {p}");
            assert!(!commands.contains_key(p), "{p} is both");
        }
        let e = schema(&["agents".into(), "set".into()]).unwrap();
        assert_eq!(
            (e["mutating"].clone(), e["idempotent"].clone()),
            (json!(true), json!(true))
        );
        assert!(e["output"]["$defs"]["agent"].is_object(), "{e}");
        assert_eq!(
            schema(&["keys".into(), "create".into()]).unwrap()["idempotent"],
            false
        );
        assert_eq!(
            schema(&["stats".into()]).unwrap()["output_passthrough"],
            true
        );
    }

    #[test]
    fn schema_path_returns_one_entry_and_unknown_paths_exit_1() {
        let e = schema(&["keys".into(), "create".into()]).unwrap();
        assert_eq!(e["name"], "keys create");
        assert_eq!(e["schema"], SCHEMA_V2);
        assert_eq!(e["auth"], "sk");
        assert_eq!(e["mutating"], true);
        assert_eq!(
            schema(&["presets".into(), "rm".into()]).unwrap()["auth"],
            "ak"
        );
        assert_eq!(schema(&["cc".into()]).unwrap()["name"], "claude");
        let e = schema(&["models".into()]).unwrap();
        let effort = schema(&["claude".into()]).unwrap()["flags"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == "effort")
            .cloned()
            .unwrap();
        assert_eq!(effort["type"], "enum");
        assert_eq!(e["mutating"], false);
        for bad in [
            vec!["nope"],
            vec!["keys", "nope"],
            vec!["keys", "create", "x"],
        ] {
            let path: Vec<String> = bad.iter().map(|s| s.to_string()).collect();
            let err = schema(&path).unwrap_err();
            assert_eq!(
                crate::exit::classify(&err).0,
                crate::exit::NOT_FOUND,
                "{bad:?}"
            );
        }
    }

    #[test]
    fn agents_guide_names_json_mode_and_exit_codes() {
        let g = agents_guide();
        for want in [
            "--json",
            "ANYR_OUTPUT=json",
            "commands --json",
            "Exit codes",
        ] {
            assert!(g.contains(want), "{want}");
        }
        for (code, name, _) in crate::exit::CODES {
            assert!(g.contains(&format!("{code}")) && g.contains(name), "{name}");
        }
    }

    #[test]
    fn compact_schema_matches_the_value_tree_byte_for_byte() {
        let tree = serde_json::to_string(&schema_tree()).unwrap();
        assert_eq!(schema_compact(), tree);
    }
}
