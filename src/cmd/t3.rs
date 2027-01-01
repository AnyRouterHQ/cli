//! `anyr t3`: set up T3 Code (https://t3.codes) with AnyRouter and start it.
//!
//! T3 Code reads its providers from one settings file. anyr adds instances
//! there whose binary is a wrapper it writes next to the config; the wrapper
//! reads the saved login at run time, so T3 Code never holds the key.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::auth::acquire_api_key;
use crate::claude_settings::replace;
use crate::cmd::dispatch::{config_path, USAGE};
use crate::cmd::login::persist_login;
use crate::config::{ensure_private_dir, load_config, write_private};
use crate::hosted;
use crate::install::{agent_available, find_on_path};
use crate::key::{profile_for_agent, resolve_base_url, resolve_launch_key};
use crate::parse::{get_string_flag, FlagValue, ParsedArgs};
use crate::spawn::{display_model_id, redact_value};
use crate::term;

const CLAUDE_ID: &str = "anyr_claude";
const TEXT_MODEL: &str = "textGenerationModelSelection";
/// Other settings that can name an instance. T3 Code clears the same ones
/// when an instance is removed in its own settings page.
const OTHER_SELECTIONS: &[&str] = &[
    "defaultModelSelection",
    "fallbackModelSelection",
    "sourceControlWriterModelSelection",
    "reviewGuideModelSelection",
    "speechPostProcessingModelSelection",
];

/// One provider instance anyr adds to T3 Code.
struct Instance {
    agent: &'static str,
    id: &'static str,
    driver: &'static str,
    name: &'static str,
    binary: PathBuf,
}

fn instances(bin_dir: &Path) -> [Instance; 2] {
    [
        Instance {
            agent: "claude",
            id: CLAUDE_ID,
            driver: "claudeAgent",
            name: "AnyRouter",
            binary: bin_dir.join("anyr-claude"),
        },
        Instance {
            agent: "codex",
            id: "anyr_codex",
            driver: "codex",
            name: "AnyRouter Codex",
            binary: bin_dir.join("anyr-codex"),
        },
    ]
}

impl Instance {
    /// anyr's own entry in `settings`: its id, pointing at its wrapper.
    fn is_in(&self, settings: &Value) -> bool {
        settings["providerInstances"][self.id]["config"]["binaryPath"].as_str()
            == self.binary.to_str()
    }
}

/// `settings` with `added` (instance, model) in it, and nothing else changed.
/// The text generation model moves to AnyRouter when the Claude instance is
/// new, or when `--model` was given and it is there already.
fn with_instances(
    settings: &Value,
    added: &[(&Instance, String)],
    model_given: bool,
) -> Result<Value, String> {
    let not_t3 = || "the file is JSON but not T3 Code settings".to_string();
    let mut next = settings.clone();
    let root = next.as_object_mut().ok_or_else(not_t3)?;
    for (instance, model) in added {
        let all = root
            .entry("providerInstances")
            .or_insert_with(|| json!({}))
            .as_object_mut()
            .ok_or_else(not_t3)?;
        if all.contains_key(instance.id) && !instance.is_in(settings) {
            return Err(format!(
                "it already has an instance with the id {} that anyr did not add; rename or remove it",
                instance.id
            ));
        }
        let entry = all.entry(instance.id).or_insert_with(|| {
            json!({
                "driver": instance.driver,
                "displayName": instance.name,
                "config": { "binaryPath": instance.binary },
            })
        });
        let config = entry["config"].as_object_mut().ok_or_else(not_t3)?;
        let models = config
            .entry("customModels")
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(not_t3)?;
        // An entry is an id, or an object with the id as `slug`.
        if !models
            .iter()
            .any(|m| m.as_str().or(m["slug"].as_str()) == Some(model))
        {
            models.insert(0, json!(model));
        }
        let is_new = !instance.is_in(settings);
        let is_picked = settings[TEXT_MODEL]["instanceId"] == instance.id;
        if instance.id == CLAUDE_ID && (is_new || (model_given && is_picked)) {
            root.insert(
                TEXT_MODEL.into(),
                json!({ "instanceId": instance.id, "model": model }),
            );
        }
    }
    Ok(next)
}

/// `settings` without anyr's instances. The text generation model goes back to
/// the one in `backup` when it still points at an instance that is going.
fn without_instances(settings: &Value, all: &[Instance], backup: Option<&Value>) -> Value {
    let gone: Vec<&str> = all
        .iter()
        .filter(|i| i.is_in(settings))
        .map(|i| i.id)
        .collect();
    let mut next = settings.clone();
    let Some(root) = next.as_object_mut().filter(|_| !gone.is_empty()) else {
        return next;
    };
    let names_gone = |v: &Value| {
        v["instanceId"]
            .as_str()
            .is_some_and(|id| gone.contains(&id))
    };
    if let Some(all) = root
        .get_mut("providerInstances")
        .and_then(Value::as_object_mut)
    {
        all.retain(|id, _| !gone.contains(&id.as_str()));
        if all.is_empty() {
            root.remove("providerInstances");
        }
    }
    if root.get(TEXT_MODEL).is_some_and(names_gone) {
        match backup
            .and_then(|b| b.get(TEXT_MODEL))
            .filter(|v| !names_gone(v))
        {
            Some(before) => root.insert(TEXT_MODEL.into(), before.clone()),
            None => root.remove(TEXT_MODEL),
        };
    }
    for key in OTHER_SELECTIONS {
        if root.get(*key).is_some_and(names_gone) {
            root.remove(*key);
        }
    }
    next
}

/// T3 Code's settings file: the desktop app and the `t3` command share it.
fn settings_path(env: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    let set = |name: &str| env.get(name).map(|v| v.trim()).filter(|v| !v.is_empty());
    let home = set("HOME").map(PathBuf::from);
    let base = match (set("T3CODE_HOME"), home) {
        (Some(dir), Some(home)) if dir.starts_with("~/") => home.join(&dir[2..]),
        (Some(dir), _) => PathBuf::from(dir),
        (None, Some(home)) => home.join(".t3"),
        (None, None) => return Err("T3 Code keeps its settings in $HOME/.t3; set HOME.".into()),
    };
    Ok(base.join("userdata").join("settings.json"))
}

fn backup_path(settings: &Path) -> PathBuf {
    settings.with_file_name("settings.json.anyr-backup")
}

/// The settings, or None when T3 Code has not written any yet. A file anyr
/// cannot read is an error, so it is never overwritten.
fn read_settings(path: &Path) -> Result<Option<Value>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(unchanged(path, &e.to_string())),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|e| unchanged(path, &format!("it is not plain JSON ({e})")))
}

fn unchanged(path: &Path, why: &str) -> String {
    format!(
        "Nothing was changed in {}: {why}.\n{} fix the file, or add the provider in T3 Code under Settings, Providers",
        path.display(),
        term::dim("hint:")
    )
}

fn write_settings(path: &Path, settings: &Value) -> Result<(), String> {
    let body = format!("{settings:#}\n");
    let written = if path.exists() {
        replace(path, &body)
    } else {
        path.parent()
            .map_or(Ok(()), ensure_private_dir)
            .and_then(|()| write_private(path, body.as_bytes()))
    };
    written.map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// Where a running T3 Code answers, from the file it keeps while it runs.
fn running(settings: &Path) -> Option<String> {
    let text = std::fs::read_to_string(settings.with_file_name("server-runtime.json")).ok()?;
    let state: Value = serde_json::from_str(&text).ok()?;
    let port = u16::try_from(state["port"].as_u64()?).ok()?;
    let host = match state["host"].as_str() {
        None | Some("0.0.0.0" | "::" | "[::]") => "127.0.0.1",
        Some(host) => host,
    };
    // The file outlives a crash, so ask the port.
    let address = std::net::ToSocketAddrs::to_socket_addrs(&(host, port))
        .ok()?
        .next()?;
    std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(500)).ok()?;
    Some(state["origin"].as_str()?.to_string())
}

fn write_wrapper(path: &Path, text: &str) -> Result<(), String> {
    let written = path
        .parent()
        .map_or(Ok(()), ensure_private_dir)
        .and_then(|()| {
            // T3 Code may be starting the old one: replace it in one step.
            let tmp = path.with_extension(format!("new-{}", std::process::id()));
            write_private(&tmp, text.as_bytes())?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700))?;
            }
            std::fs::rename(&tmp, path)
        });
    written.map_err(|e| format!("Could not write {}: {e}", path.display()))
}

/// The directories an app needs on PATH to run `agent`: its own, and node's.
fn path_dirs(agent: &str) -> Vec<String> {
    let mut dirs = Vec::new();
    for file in [Some(agent.to_string()), find_on_path("node")]
        .into_iter()
        .flatten()
    {
        if let Some(dir) = Path::new(&file).parent().filter(|d| d.is_absolute()) {
            let dir = dir.to_string_lossy().into_owned();
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

/// T3 Code starts agents long after this run, so the login must be a saved
/// one: a key from the environment would be gone by then.
fn ensure_saved_login(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<(), String> {
    let mut saved_only = env.clone();
    saved_only.remove("ANYROUTER_API_KEY");
    let config = load_config(&config_path(parsed, env))?;
    if resolve_launch_key(&parsed.flags, &saved_only, config.as_ref(), "claude").is_some() {
        return Ok(());
    }
    // A dry-run only previews. The key may be in the environment or `--key`.
    // A real setup still needs a saved login: T3 Code starts the agent later.
    if parsed.flag_true("dry-run")
        && resolve_launch_key(&parsed.flags, env, config.as_ref(), "claude").is_some()
    {
        return Ok(());
    }
    if parsed.flag_true("dry-run") || term::agent_mode(parsed, env) {
        return Err(crate::exit::tag(
            crate::exit::AUTH,
            format!(
                "T3 Code uses your saved AnyRouter login, and there is none\n{} run `{} login`",
                term::dim("hint:"),
                crate::help::invoked_bin()
            ),
        ));
    }
    let stored = config
        .as_ref()
        .and_then(|c| profile_for_agent(c, &parsed.flags, &saved_only, "claude"));
    let base = resolve_base_url(&parsed.flags, stored)?;
    let acquired = acquire_api_key(&parsed.flags, &saved_only, &base, Some("claude"))?;
    persist_login(parsed, &saved_only, &acquired.api_key, &acquired.source).map(|_| ())
}

/// `parsed` with the `--profile` and `--model` of the last setup where this run
/// names none: a plain `anyr t3` must not move T3 Code to another account.
fn with_saved_flags(parsed: &ParsedArgs, wrapper: &Path) -> ParsedArgs {
    let mut parsed = parsed.clone();
    let text = std::fs::read_to_string(wrapper).unwrap_or_default();
    for name in ["profile", "model"] {
        if let Some(value) = hosted::wrapper_flag(&text, name) {
            parsed
                .flags
                .entry(name.into())
                .or_insert(FlagValue::Value(value));
        }
    }
    parsed
}

/// `instance, model` of a selection, for people.
fn selection(value: Option<&Value>) -> String {
    match value.filter(|v| v.is_object()) {
        Some(v) => format!(
            "{}, {}",
            v["instanceId"].as_str().unwrap_or("?"),
            v["model"].as_str().unwrap_or("?")
        ),
        None => "T3 Code's default".into(),
    }
}

pub(crate) fn run_t3(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<i32, String> {
    if cfg!(windows) {
        return Err(
            "anyr t3 works on macOS and Linux. On Windows, add an ACP provider in T3 Code with the command `anyr acp claude`."
                .into(),
        );
    }
    let raw_from = parsed.raw_from.unwrap_or(parsed.passthrough.len());
    let (words, t3_args) = parsed.passthrough.split_at(raw_from);
    if let Some(word) = words.first() {
        return Err(format!(
            "{USAGE}Unknown argument \"{word}\". Put T3 Code's own arguments after `--`."
        ));
    }
    let config = std::path::absolute(config_path(parsed, env)).map_err(|e| e.to_string())?;
    let all = instances(&config.with_file_name("bin"));
    let settings = settings_path(env)?;
    if parsed.flag_true("remove") {
        return remove(parsed, &settings, &all);
    }
    let model_given = get_string_flag(&parsed.flags, "model").is_some();
    let kept = with_saved_flags(parsed, &all[0].binary);
    let parsed = &kept;
    let before = read_settings(&settings)?;
    ensure_saved_login(parsed, env)?;

    let dry_run = parsed.flag_true("dry-run");
    let json_mode = parsed.flag_true("json");
    let anyr = hosted::own_path()?;
    let mut flags = vec![("config", config.to_string_lossy().into_owned())];
    for name in ["profile", "model"] {
        if let Some(value) = get_string_flag(&parsed.flags, name) {
            flags.push((name, value));
        }
    }
    let mut added = Vec::new();
    let mut wrappers = Vec::new();
    let mut endpoint = String::new();
    let mut key_line = String::new();
    for instance in &all {
        let session = hosted::session(instance.agent, parsed, env)?;
        if endpoint.is_empty() && instance.id == CLAUDE_ID {
            endpoint = session.base_url.clone();
            if let Some(token) = session.env.get("ANTHROPIC_AUTH_TOKEN") {
                key_line = format!(
                    "ANTHROPIC_AUTH_TOKEN={}",
                    redact_value("ANTHROPIC_AUTH_TOKEN", token)
                );
            }
        }
        // Claude Code is the one the setup is about; Codex only when present.
        if instance.id != CLAUDE_ID && !agent_available(instance.agent, &session.command, env) {
            continue;
        }
        // A dry-run writes nothing, so a missing agent is not an error.
        let agent = if dry_run {
            session.command.clone()
        } else {
            hosted::agent_path(instance.agent, &session.command, env)?
        };
        wrappers.push((
            &instance.binary,
            hosted::wrapper(instance.agent, &anyr, &path_dirs(&agent), &flags),
        ));
        added.push((instance, display_model_id(&session.model)));
    }
    let old = before.clone().unwrap_or_else(|| Value::Object(Map::new()));
    let new =
        with_instances(&old, &added, model_given).map_err(|why| unchanged(&settings, &why))?;
    let changed = new != old;
    let backup = backup_path(&settings);
    if !dry_run {
        for (path, text) in &wrappers {
            write_wrapper(path, text)?;
        }
        if changed {
            // The backup is the file from before anyr's first change.
            if !all.iter().any(|i| i.is_in(&old)) {
                let kept = match &before {
                    Some(_) => std::fs::read(&settings).and_then(|b| write_private(&backup, &b)),
                    None => std::fs::remove_file(&backup).or(Ok(())),
                };
                kept.map_err(|e| format!("Could not write {}: {e}", backup.display()))?;
            }
            write_settings(&settings, &new)?;
        }
    }
    let live = running(&settings);
    if json_mode {
        crate::cmd::view::print_json(&json!({
            "settings": settings,
            "changed": changed,
            "dry_run": dry_run,
            "running": live,
            "instances": added.iter().map(|(i, model)| json!({
                "id": i.id, "name": i.name, "agent": i.agent, "binary_path": i.binary, "model": model,
            })).collect::<Vec<_>>(),
            "text_generation": {
                "before": old.get(TEXT_MODEL),
                "now": new.get(TEXT_MODEL),
            },
        }));
        return Ok(0);
    }
    println!(
        "{}",
        match (dry_run, changed) {
            (true, _) => "Would set up T3 Code with AnyRouter:",
            (false, true) => "T3 Code is set up with AnyRouter:",
            (false, false) => "T3 Code is already set up with AnyRouter:",
        }
    );
    for (instance, model) in &added {
        println!(
            "  {:<16} {model}  ({})",
            instance.name,
            instance.binary.display()
        );
    }
    let (was, now) = (old.get(TEXT_MODEL), new.get(TEXT_MODEL));
    if was != now {
        println!(
            "  {:<16} {} (was {})",
            "Text generation",
            selection(now),
            selection(was)
        );
    }
    if let Some(profile) = get_string_flag(&parsed.flags, "profile") {
        println!("  {:<16} {profile}", "Account");
    }
    println!("  {:<16} {}", "Settings", settings.display());
    if dry_run {
        if !endpoint.is_empty() {
            // A base URL may carry a password. Show the host, never the secret.
            println!(
                "  {:<16} {}",
                "Endpoint",
                crate::key::hide_url_password(&endpoint)
            );
        }
        if !key_line.is_empty() {
            println!("  {:<16} {key_line}", "Key");
        }
        return Ok(0);
    }
    println!("Undo with `{} t3 --remove`.", crate::help::invoked_bin());
    // T3 Code starts a provider on its first built-in model, not on ours.
    println!(
        "In T3 Code, open the model menu and pick {} under AnyRouter.",
        added[0].1
    );
    if let Some(origin) = live {
        println!("T3 Code is running at {origin} and picks this up by itself.");
        return Ok(0);
    }
    if parsed.flag_true("no-launch") {
        return Ok(0);
    }
    start(t3_args)
}

/// Start T3 Code in this terminal: the installed `t3`, else through npx.
fn start(args: &[String]) -> Result<i32, String> {
    let (command, mut all) = match (find_on_path("t3"), find_on_path("npx")) {
        (Some(t3), _) => (t3, Vec::new()),
        (None, Some(npx)) => (npx, vec!["-y".to_string(), "t3@latest".to_string()]),
        (None, None) => {
            return Err(crate::exit::tag(
                crate::exit::AGENT_NOT_INSTALLED,
                "T3 Code is set up but was not started: neither t3 nor npx is on PATH. Open the T3 Code app, or install Node.js and run `npx t3@latest`.",
            ))
        }
    };
    all.extend_from_slice(args);
    println!("Starting T3 Code…");
    Ok(hosted::exec(&command, &all, &BTreeMap::new()))
}

fn remove(parsed: &ParsedArgs, settings: &Path, all: &[Instance]) -> Result<i32, String> {
    let backup = backup_path(settings);
    let before = read_settings(settings)?.unwrap_or(Value::Null);
    // An unreadable backup only means T3 Code's default comes back instead.
    let saved = read_settings(&backup).ok().flatten();
    let after = without_instances(&before, all, saved.as_ref());
    let changed = after != before;
    let dry_run = parsed.flag_true("dry-run");
    if !dry_run {
        if changed {
            write_settings(settings, &after)?;
        }
        // The wrappers go last: T3 Code no longer names them.
        for file in all.iter().map(|i| &i.binary).chain([&backup]) {
            match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                    return Err(format!("Could not remove {}: {e}", file.display()))
                }
                _ => {}
            }
        }
    }
    let (was, now) = (before.get(TEXT_MODEL), after.get(TEXT_MODEL));
    if parsed.flag_true("json") {
        crate::cmd::view::print_json(&json!({
            "settings": settings,
            "changed": changed,
            "dry_run": dry_run,
            "running": running(settings),
            "instances": [],
            "text_generation": { "before": was, "now": now },
        }));
        return Ok(0);
    }
    println!(
        "{}",
        match (changed, dry_run) {
            (false, _) => "T3 Code has no AnyRouter setup from anyr.",
            (true, true) => "Would remove AnyRouter from T3 Code.",
            (true, false) => "Removed AnyRouter from T3 Code.",
        }
    );
    if was != now {
        println!(
            "Text generation: {} (was {})",
            selection(now),
            selection(was)
        );
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> [Instance; 2] {
        instances(Path::new("/a/bin"))
    }

    fn add(settings: &Value, model: &str, given: bool) -> Result<Value, String> {
        let all = all();
        let added: Vec<_> = all.iter().map(|i| (i, model.to_string())).collect();
        with_instances(settings, &added, given)
    }

    fn user_settings() -> Value {
        json!({
            "theme": "dark",
            "providerInstances": { "work": { "driver": "codex", "config": { "binaryPath": "/w" } } },
            "textGenerationModelSelection": { "instanceId": "work", "model": "gpt-6-luna" },
        })
    }

    #[test]
    fn adding_keeps_the_users_settings_and_removing_puts_them_back() {
        let before = user_settings();
        let after = add(&before, "anyrouter/auto", false).unwrap();
        assert_eq!(after["theme"], "dark");
        assert_eq!(
            after["providerInstances"]["work"],
            before["providerInstances"]["work"]
        );
        assert_eq!(
            after["providerInstances"][CLAUDE_ID]["config"],
            json!({ "binaryPath": Path::new("/a/bin").join("anyr-claude"), "customModels": ["anyrouter/auto"] })
        );
        assert_eq!(after[TEXT_MODEL]["instanceId"], CLAUDE_ID);
        assert_eq!(without_instances(&after, &all(), Some(&before)), before);
    }

    #[test]
    fn a_second_run_changes_nothing_and_keeps_later_choices() {
        let mut once = add(&json!({}), "anyrouter/auto", false).unwrap();
        assert_eq!(add(&once, "anyrouter/auto", false).unwrap(), once);
        // The user renamed ours and moved text generation elsewhere.
        once["providerInstances"][CLAUDE_ID]["displayName"] = json!("Mine");
        once[TEXT_MODEL] = json!({ "instanceId": "codex", "model": "x" });
        let again = add(&once, "z-ai/glm-5.2", true).unwrap();
        assert_eq!(again["providerInstances"][CLAUDE_ID]["displayName"], "Mine");
        assert_eq!(again[TEXT_MODEL], once[TEXT_MODEL]);
        assert_eq!(
            again["providerInstances"][CLAUDE_ID]["config"]["customModels"],
            json!(["z-ai/glm-5.2", "anyrouter/auto"])
        );
        // Removing leaves that choice alone too.
        let removed = without_instances(&again, &all(), None);
        assert_eq!(removed, json!({ TEXT_MODEL: once[TEXT_MODEL] }));
    }

    #[test]
    fn an_instance_the_user_made_is_never_taken_over() {
        let theirs = json!({ "providerInstances": { CLAUDE_ID: { "driver": "claudeAgent" } } });
        assert!(add(&theirs, "m", false).unwrap_err().contains(CLAUDE_ID));
        assert_eq!(without_instances(&theirs, &all(), None), theirs);
        for odd in [json!([]), json!({ "providerInstances": 3 })] {
            assert!(add(&odd, "m", false).is_err(), "{odd}");
        }
    }

    #[test]
    fn removing_clears_every_choice_that_named_our_instance() {
        let mut after = add(&json!({}), "m", false).unwrap();
        after["defaultModelSelection"] = json!({ "instanceId": CLAUDE_ID, "model": "m" });
        assert_eq!(without_instances(&after, &all(), None), json!({}));
    }
}
