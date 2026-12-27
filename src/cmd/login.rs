use std::collections::BTreeMap;

use crate::auth::acquire_api_key;
use crate::config::{
    create_default_profile, load_config, upsert_profile, write_config, Config, DefaultProfileInput,
    DEFAULT_PROFILE,
};
use crate::http::validate_key;
use crate::key::{mask_api_key, resolve_base_url};
use crate::parse::{get_string_flag, ParsedArgs};
use crate::term;

use crate::cmd::dispatch::{canonical_command, config_path};
use crate::cmd::key_audit::{offer_revoke_previous, previous_device_key};

/// What a login wrote.
pub(crate) struct Saved {
    pub path: std::path::PathBuf,
    pub account: String,
    pub base: String,
    pub previous_key: Option<String>,
}

/// The account a login is for: `account`, then `--profile`, then the active one.
fn account_name(parsed: &ParsedArgs, existing: Option<&Config>, account: Option<&str>) -> String {
    account
        .map(str::to_string)
        .or_else(|| get_string_flag(&parsed.flags, "profile"))
        .unwrap_or_else(|| {
            existing.map_or_else(|| DEFAULT_PROFILE.into(), |c| c.active_profile.clone())
        })
}

/// Check the key with the gateway and store it as the account's key, the
/// active account from now on, except when an agent bound to it asked for
/// the sign-in (`launch_tool` is set) and another account is signed in and active (see
/// `keeps_active`). `launch_tool` is the agent the user is signing
/// in to launch, if any. Prints nothing, so the launcher can call it.
pub(crate) fn save_login(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    key: &str,
    account: Option<&str>,
    launch_tool: Option<&str>,
) -> Result<Saved, String> {
    save_login_unless(parsed, env, key, account, launch_tool, &|| false)
}

/// `save_login`, except that nothing is written when `cancelled` says so once
/// the gateway has accepted the key: checking the key takes seconds, and a
/// login the user backed out of must not save a key after the screen said
/// "not signed in". That is the `Cancelled.` error.
pub(crate) fn save_login_unless(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    key: &str,
    account: Option<&str>,
    launch_tool: Option<&str>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Saved, String> {
    let path = config_path(parsed, env);
    let existing = load_config(&path)?;
    let name = account_name(parsed, existing.as_ref(), account);
    // What a relogin keeps is the account's own. A new account starts clean,
    // on the gateway the active account uses.
    let stored = existing.as_ref().and_then(|c| c.profiles.get(&name));
    let active = existing
        .as_ref()
        .and_then(|c| c.profiles.get(&c.active_profile));
    let base = resolve_base_url(&parsed.flags, stored.or(active))?;
    validate_key(&base, key)?;
    if cancelled() {
        return Err("Cancelled.".into());
    }
    let keeps_active = keeps_active(existing.as_ref(), &name, launch_tool);
    let key = key.to_string();
    let previous_key = stored.and_then(|p| p.api_key.clone());
    let timeout = get_string_flag(&parsed.flags, "timeout").and_then(|s| s.parse().ok());
    let mut profile = create_default_profile(DefaultProfileInput {
        api_key: Some(key.clone()),
        base_url: Some(base.clone()),
        preset: get_string_flag(&parsed.flags, "preset"),
        timeout_ms: timeout,
        default_model: stored.and_then(|p| p.default_model.clone()),
    });
    // Clear legacy companion management keys; API keys with Key Management permission are enough.
    profile.management_key = None;
    if let Some(tool) = stored.and_then(|p| p.default_tool.clone()) {
        profile.default_tool = Some(tool);
    }
    if let Some(prev) = stored {
        profile.claude_haiku = prev.claude_haiku.clone();
        profile.claude_sonnet = prev.claude_sonnet.clone();
        profile.claude_opus = prev.claude_opus.clone();
        profile.claude_fable = prev.claude_fable.clone();
    }
    // Relay pairing and any unrecognized keys survive a relogin — re-pairing
    // the device (or losing unknown fields) on every login made credentials
    // feel like they were never persisted.
    if let Some(prev) = stored {
        profile.relay_token = prev.relay_token.clone();
        profile.relay_device_id = prev.relay_device_id.clone();
        profile.relay_device_name = prev.relay_device_name.clone();
        profile.extra = prev.extra.clone();
    }
    let mut cfg = upsert_profile(existing.unwrap_or_default(), &name, profile);
    if !keeps_active {
        cfg.active_profile = name.clone();
    }
    apply_first_run_defaults(&mut cfg, &name, launch_tool.map(str::to_string));
    write_config(&cfg, &path)?;
    Ok(Saved {
        path,
        account: name,
        base,
        previous_key,
    })
}

/// Whether signing in `name` leaves the active account alone. An agent bound
/// to `name` signs it in so that agent can launch; moving every unbound agent
/// to `name` as well would change accounts behind the user's back. Only when
/// the active account has no key is there nothing to keep. A plain
/// `anyr login --profile name` (no `launch_tool`) asks for `name` to be active.
fn keeps_active(existing: Option<&Config>, name: &str, launch_tool: Option<&str>) -> bool {
    if launch_tool.is_none() {
        return false;
    }
    let Some(cfg) = existing else { return false };
    let bound = cfg
        .agents
        .values()
        .any(|b| b.profile.as_deref().map(str::trim) == Some(name));
    let active_has_key = cfg
        .profiles
        .get(&cfg.active_profile)
        .and_then(|p| p.api_key.as_deref())
        .is_some_and(|k| !k.trim().is_empty());
    bound && cfg.active_profile != name && active_has_key
}

pub(crate) fn persist_login(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    key: &str,
    source: &str,
) -> Result<i32, String> {
    let launch_tool =
        is_launch_command(&parsed.command).then(|| canonical_command(&parsed.command));
    let saved = save_login(parsed, env, key, None, launch_tool)?;
    println!(
        "{}  {}  {}",
        term::ok("Signed in."),
        term::dim(&format!("via {source}")),
        term::dim(&format!("key {}", mask_api_key(Some(key))))
    );
    println!("{}  {}", term::dim("Saved"), saved.path.display());
    // First sign-in only: say what is already installed, so the next step is
    // an agent the user has.
    if saved.previous_key.is_none() {
        println!("{}", found_agents_line(&saved.path, env));
    }
    if matches!(source, "browser" | "device code") {
        offer_revoke_after_relogin(parsed, env, &saved.base, saved.previous_key.as_deref(), key);
    }
    if login_next_hint(&parsed.command) {
        println!(
            "{}  {} claude",
            term::dim("Next"),
            crate::help::invoked_bin()
        );
    }
    Ok(0)
}

/// `Found 2 agents  claude, codex`, or the way to get one when none is installed.
fn found_agents_line(path: &std::path::Path, env: &BTreeMap<String, String>) -> String {
    let found: Vec<&str> = crate::agents::IDS
        .iter()
        .copied()
        .filter(|id| {
            let command = crate::spawn::env_command_path(id, env)
                .unwrap_or_else(|| crate::cmd::dispatch::tool_command_for(path, id));
            crate::install::agent_available(id, &command, env)
        })
        .collect();
    // Design A's summary also names what a bare `anyr` would run: the agent
    // the card selects first, and the shared default model.
    let model = crate::key::load_config_if_present(path)
        .and_then(|c| {
            crate::config::get_active_profile(&c, None, env)
                .ok()
                .map(|p| p.default_model().to_string())
        })
        .unwrap_or_else(|| crate::config::DEFAULT_MODEL.to_string());
    let default = match (found.first(), model) {
        (Some(agent), model) => format!(
            "\n{}  {agent} {} {model}",
            term::dim("Default"),
            term::dim("on")
        ),
        _ => String::new(),
    };
    let found_line = match found.len() {
        0 => format!(
            "{}  none installed yet  {} claude",
            term::dim("Found"),
            crate::help::invoked_bin()
        ),
        1 => format!("{}  1 agent  {}", term::dim("Found"), found[0]),
        n => format!("{}  {n} agents  {}", term::dim("Found"), found.join(", ")),
    };
    format!("{found_line}{default}")
}

/// After a device login replaced this profile's device key, offer to revoke
/// the old one. Asks first and never revokes without a yes; scripted runs get
/// the command instead. A failed lookup only warns: the login already worked.
fn offer_revoke_after_relogin(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    base: &str,
    previous_key: Option<&str>,
    new_key: &str,
) {
    if previous_key.is_none_or(|k| k.trim() == new_key) {
        return;
    }
    let rows = match crate::http::fetch_keys(base, new_key) {
        Ok(rows) => rows,
        Err(err) => {
            eprintln!(
                "{}",
                term::warn(&format!(
                    "Could not check for the previous key: {}",
                    crate::exit::visible(&err)
                ))
            );
            return;
        }
    };
    let Some(prev) = previous_device_key(&rows, previous_key, new_key) else {
        return;
    };
    // DELETE /keys/{hash} refuses the sk-ar login key, so the revoke offer can
    // only be accepted here with an ak_ management key. Without one, fall back
    // to printing the command (the user can run it after exporting one).
    let management_key = crate::api::context(parsed, env)
        .ok()
        .and_then(|ctx| ctx.management_key);
    let interactive =
        management_key.is_some() && term::is_interactive() && !term::machine_output(parsed, env);
    let result = offer_revoke_previous(
        &prev,
        interactive,
        term::confirm,
        |hash| crate::http::delete_key(base, management_key.as_deref().unwrap_or(new_key), hash),
        &mut std::io::stderr(),
    );
    if let Err(err) = result {
        eprintln!("{}", term::warn(&crate::exit::visible(&err)));
    }
}

/// Pin the agent the user signed in to launch, when they have none yet. A
/// login with no agent behind it pins nothing: `anyr login` and a new account
/// are not a choice of claude.
pub(crate) fn apply_first_run_defaults(
    cfg: &mut crate::config::Config,
    profile_name: &str,
    launch_tool: Option<String>,
) {
    let Some(tool) = launch_tool else { return };
    if let Some(p) = cfg.profiles.get_mut(profile_name) {
        if p.default_tool.is_none() {
            p.default_tool = Some(tool.clone());
        }
    }
    if cfg.last_tool.is_none() {
        cfg.last_tool = Some(tool);
    }
}

pub(crate) fn is_launch_command(command: &str) -> bool {
    crate::agents::IDS.contains(&canonical_command(command))
}

pub(crate) fn login_next_hint(command: &str) -> bool {
    matches!(canonical_command(command), "login" | "setup" | "auth")
}

pub(crate) fn run_login(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let path = config_path(parsed, env);
    let existing = load_config(&path)?;
    let name = account_name(parsed, existing.as_ref(), None);
    // Plain `login` refreshes the active account; `--profile` names one.
    if get_string_flag(&parsed.flags, "profile").is_some()
        && term::is_interactive()
        && !parsed.skip_confirm()
    {
        confirm_replace(&name, existing.as_ref(), term::confirm)?;
    }
    let stored = existing.as_ref().and_then(|c| c.profiles.get(&name));
    let active = existing
        .as_ref()
        .and_then(|c| c.profiles.get(&c.active_profile));
    let base = resolve_base_url(&parsed.flags, stored.or(active))?;
    let acquired = acquire_api_key(&parsed.flags, env, &base, Some("cli"))?;
    persist_login(parsed, env, &acquired.api_key, &acquired.source)
}

/// A login replaces the account's key, so name the account first. Declining
/// stops before a browser opens or a key is read.
fn confirm_replace(
    name: &str,
    existing: Option<&Config>,
    ask: impl FnOnce(&str) -> bool,
) -> Result<(), String> {
    let has_key = existing
        .and_then(|c| c.profiles.get(name))
        .is_some_and(|p| p.api_key.is_some());
    if has_key
        && !ask(&format!(
            "Account \"{name}\" already has a key. Replace it?"
        ))
    {
        return Err("Cancelled.".into());
    }
    Ok(())
}

#[cfg(test)]
mod save_login_tests {
    use super::*;
    use crate::parse::FlagValue;
    use std::io::{Read, Write};

    /// A gateway that says 200 to every request, so `validate_key` passes.
    fn gateway() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/api", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut s) = stream else { return };
                let mut buf = [0u8; 2048];
                let _ = s.read(&mut buf);
                let _ = s.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
                );
            }
        });
        base
    }

    fn home(tag: &str, config: &str) -> (crate::test_dir::TestDir, BTreeMap<String, String>) {
        let dir = crate::test_dir::TestDir::new(&format!("anyr-login-{tag}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.yaml"), config).unwrap();
        let env = BTreeMap::from([("ANYROUTER_HOME".to_string(), dir.display().to_string())]);
        (dir, env)
    }

    fn parsed(base: &str) -> ParsedArgs {
        let mut p = ParsedArgs {
            command: "menu".into(),
            ..Default::default()
        };
        p.flags
            .insert("base-url".into(), FlagValue::Value(base.into()));
        p
    }

    #[test]
    fn the_found_line_counts_installed_agents() {
        // WHY: the first sign-in should end on an agent the user already has.
        let (dir, mut env) = home("found", "");
        let path = dir.join("config.yaml");
        env.insert("ANYR_AGENTS".into(), "claude,codex".into());
        let line = crate::key::mask_secrets(&found_agents_line(&path, &env));
        assert!(
            line.contains("2 agents") && line.contains("claude, codex"),
            "{line}"
        );
        assert!(
            line.contains("Default") && line.contains("claude on "),
            "{line}"
        );
        env.insert("ANYR_AGENTS".into(), "none".into());
        let none = found_agents_line(&path, &env);
        assert!(
            none.contains("none installed") && !none.contains("Default"),
            "{none}"
        );
    }

    #[test]
    fn a_new_account_does_not_inherit_the_active_accounts_relay_pairing() {
        // WHY: the relay token is a credential for one account's devices.
        let base = gateway();
        let (dir, env) = home(
            "new",
            "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-old\n    relay_token: rk_default-device\n    relay_device_id: dev_1\n    default_model: z/glm\n    default_tool: opencode\n",
        );
        save_login(&parsed(&base), &env, "sk-ar-v1-new", Some("work2"), None).unwrap();
        let cfg = load_config(&dir.join("config.yaml")).unwrap().unwrap();
        let work2 = &cfg.profiles["work2"];
        assert_eq!(work2.api_key.as_deref(), Some("sk-ar-v1-new"));
        assert_eq!(work2.relay_token, None);
        assert_eq!(work2.relay_device_id, None);
        assert_ne!(work2.default_model.as_deref(), Some("z/glm"));
        // WHY: adding an account is not choosing an agent.
        assert_eq!(work2.default_tool, None);
        let old = &cfg.profiles["default"];
        assert_eq!(old.relay_token.as_deref(), Some("rk_default-device"));
        assert_eq!(old.api_key.as_deref(), Some("sk-ar-v1-old"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_relogin_keeps_that_accounts_relay_pairing() {
        let base = gateway();
        let (dir, env) = home(
            "again",
            "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-old\n  work:\n    api_key: sk-ar-v1-w\n    relay_token: rk_work-device\n",
        );
        save_login(&parsed(&base), &env, "sk-ar-v1-new", Some("work"), None).unwrap();
        let cfg = load_config(&dir.join("config.yaml")).unwrap().unwrap();
        assert_eq!(
            cfg.profiles["work"].relay_token.as_deref(),
            Some("rk_work-device")
        );
        assert_eq!(cfg.active_profile, "work");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signing_in_an_agents_own_account_leaves_the_active_account_alone() {
        // WHY: Enter on a keyless bound agent signed `work` in and made it
        // active, so every unbound agent moved to `work` too.
        let base = gateway();
        let (dir, env) = home(
            "bound",
            "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-old\n  work:\n    default_model: z/glm\nagents:\n  claude:\n    profile: work\n",
        );
        save_login(
            &parsed(&base),
            &env,
            "sk-ar-v1-new",
            Some("work"),
            Some("claude"),
        )
        .unwrap();
        let cfg = load_config(&dir.join("config.yaml")).unwrap().unwrap();
        assert_eq!(
            cfg.profiles["work"].api_key.as_deref(),
            Some("sk-ar-v1-new")
        );
        assert_eq!(
            cfg.active_profile, "default",
            "unbound agents stay on default"
        );
        assert_eq!(
            cfg.agent_binding("claude").unwrap().profile.as_deref(),
            Some("work")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signing_in_a_bound_account_activates_it_when_no_active_account_has_a_key() {
        // WHY: with nothing signed in, the account just signed in is the only
        // one every unbound agent could use.
        let base = gateway();
        let (dir, env) = home(
            "bound-none",
            "active_profile: default\nprofiles:\n  default:\n    default_model: z/glm\n  work:\n    default_model: z/glm\nagents:\n  claude:\n    profile: work\n",
        );
        save_login(
            &parsed(&base),
            &env,
            "sk-ar-v1-new",
            Some("work"),
            Some("claude"),
        )
        .unwrap();
        let cfg = load_config(&dir.join("config.yaml")).unwrap().unwrap();
        assert_eq!(cfg.active_profile, "work");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn signing_in_to_launch_an_agent_saves_that_agent() {
        // WHY: the launcher runs as `menu`; pinning what the command line
        // says would pin claude for someone who picked opencode.
        let base = gateway();
        let (dir, env) = home("tool", "");
        save_login(&parsed(&base), &env, "sk-ar-v1-new", None, Some("opencode")).unwrap();
        let cfg = load_config(&dir.join("config.yaml")).unwrap().unwrap();
        assert_eq!(
            cfg.profiles["default"].default_tool.as_deref(),
            Some("opencode")
        );
        assert_eq!(cfg.last_tool.as_deref(), Some("opencode"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_login_over_an_unreadable_config_changes_nothing() {
        let base = gateway();
        let broken = "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-old\nprofiles: [\n";
        let (dir, env) = home("broken", broken);
        let err = save_login(&parsed(&base), &env, "sk-ar-v1-new", None, None)
            .err()
            .unwrap();
        assert!(err.contains("line 5"), "{err}");
        assert_eq!(
            std::fs::read_to_string(dir.join("config.yaml")).unwrap(),
            broken
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn replacing_a_saved_key_asks_first() {
        let cfg = crate::config::parse_config(
            "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-a\n  bare:\n    default_model: z/glm\n",
        );
        let said = std::cell::RefCell::new(String::new());
        let no = |q: &str| {
            *said.borrow_mut() = q.to_string();
            false
        };
        assert_eq!(
            confirm_replace("default", Some(&cfg), no),
            Err("Cancelled.".into())
        );
        assert!(said.borrow().contains("\"default\""), "{}", said.borrow());
        assert!(confirm_replace("default", Some(&cfg), |_| true).is_ok());
        // Nothing to lose: a new name, a name without a key, or no config.
        for (name, c) in [("new", Some(&cfg)), ("bare", Some(&cfg)), ("default", None)] {
            assert!(confirm_replace(name, c, |_| panic!("asked about {name}")).is_ok());
        }
    }
}

#[cfg(test)]
mod persist_login_tests {
    use super::*;
    use crate::config::{parse_config, serialize_config, Config, Profile};

    #[test]
    fn a_login_with_no_agent_pins_none() {
        // WHY: `l` and `n` in the launcher wrote default_tool and last_tool
        // as claude for a user who had picked nothing, and Home then listed
        // claude first for good.
        let mut cfg = Config::default();
        cfg.profiles.insert("default".into(), Profile::default());
        apply_first_run_defaults(&mut cfg, "default", None);
        assert_eq!(cfg.last_tool, None);
        assert_eq!(cfg.profiles["default"].default_tool, None);
        assert!(login_next_hint("login"));
        assert!(login_next_hint("auth"));
        assert!(!login_next_hint("menu"));
        assert!(!login_next_hint("claude"));
    }

    #[test]
    fn named_launch_pins_that_agent_and_relogin_keeps_it() {
        let mut cfg = Config::default();
        cfg.profiles.insert("default".into(), Profile::default());
        apply_first_run_defaults(&mut cfg, "default", Some("codex".into()));
        assert_eq!(cfg.last_tool.as_deref(), Some("codex"));
        apply_first_run_defaults(&mut cfg, "default", Some("claude".into()));
        assert_eq!(
            cfg.profiles
                .get("default")
                .and_then(|p| p.default_tool.as_deref()),
            Some("codex"),
            "relogin must not overwrite an existing default_tool"
        );
    }

    #[test]
    fn relogin_preserves_relay_pairing_and_extra_fields() {
        // Simulates persist_login's profile-rebuild: stored fields must carry
        // over or every login drops relay pairing and unrecognized keys.
        let before = "\
active_profile: default
profiles:
  default:
    api_key: sk-ar-v1-old-key
    base_url: https://anyrouter.dev/api
    pinned_preset: \"@preset/coding-stack\"
    default_model: anthropic/claude-sonnet-4.6
    default_tool: codex
    claude_haiku: z/glm
    timeout_ms: 3000000
    relay_token: rk_device-token
    relay_device_id: dev_abc
    future_field: keep-me
";
        let cfg = parse_config(before);
        let stored = cfg.profiles.get("default");

        // The rebuild in persist_login: fresh default + carried-over fields.
        let mut profile = create_default_profile(DefaultProfileInput {
            api_key: Some("sk-ar-v1-new-key".into()),
            base_url: stored.map(|p| p.base_url().to_string()),
            preset: None,
            timeout_ms: None,
            default_model: stored.and_then(|p| p.default_model.clone()),
        });
        profile.management_key = None;
        if let Some(tool) = stored.and_then(|p| p.default_tool.clone()) {
            profile.default_tool = Some(tool);
        }
        if let Some(prev) = stored {
            for slot in [
                "claude_haiku",
                "claude_sonnet",
                "claude_opus",
                "claude_fable",
            ] {
                let value = match slot {
                    "claude_haiku" => prev.claude_haiku.clone(),
                    "claude_sonnet" => prev.claude_sonnet.clone(),
                    "claude_opus" => prev.claude_opus.clone(),
                    _ => prev.claude_fable.clone(),
                };
                if let Some(v) = value {
                    match slot {
                        "claude_haiku" => profile.claude_haiku = Some(v),
                        "claude_sonnet" => profile.claude_sonnet = Some(v),
                        "claude_opus" => profile.claude_opus = Some(v),
                        _ => profile.claude_fable = Some(v),
                    }
                }
            }
            profile.relay_token = prev.relay_token.clone();
            profile.relay_device_id = prev.relay_device_id.clone();
            profile.relay_device_name = prev.relay_device_name.clone();
            profile.extra = prev.extra.clone();
        }

        let out = parse_config(&serialize_config(&upsert_profile(cfg, "default", profile)));
        let p = out.profiles.get("default").unwrap();
        assert_eq!(p.api_key.as_deref(), Some("sk-ar-v1-new-key"));
        assert_eq!(p.relay_token.as_deref(), Some("rk_device-token"));
        assert_eq!(p.relay_device_id.as_deref(), Some("dev_abc"));
        assert_eq!(
            p.default_model.as_deref(),
            Some("anthropic/claude-sonnet-4.6")
        );
        assert_eq!(p.default_tool.as_deref(), Some("codex"));
        assert_eq!(
            p.extra.get("future_field").and_then(|v| v.as_str()),
            Some("keep-me")
        );
    }

    fn bound_config() -> Config {
        let mut cfg = parse_config(
            "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-a\n  work:\n    api_key: sk-ar-v1-b\nagents:\n  claude:\n    profile: work\n",
        );
        cfg.active_profile = "default".into();
        cfg
    }

    #[test]
    fn a_launcher_sign_in_of_a_bound_account_keeps_the_active_one() {
        // WHY: signing work in so claude can launch must not move every
        // unbound agent to work.
        let cfg = bound_config();
        assert!(keeps_active(Some(&cfg), "work", Some("claude")));
    }

    #[test]
    fn a_plain_login_of_a_bound_account_makes_it_active() {
        // WHY: `anyr login --profile work` kept default active, and said
        // nothing, so the next command ran as the other account.
        let cfg = bound_config();
        assert!(!keeps_active(Some(&cfg), "work", None));
    }
}
