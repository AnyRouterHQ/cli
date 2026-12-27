//! `anyr menu` and bare `anyr`: gather the facts, pick a driver, and run the
//! effects the launcher asks for. Every write goes through `settings::set`, the
//! same code as `anyr config set`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::agents::Agent;
use crate::cmd::dispatch::{
    config_path, persist_tool_command, tool_command_for, tui_wants_dump, CreditsCache,
};
use crate::cmd::launch::run_launch;
use crate::cmd::login::save_login_unless;
use crate::cmd::models::{models_for_picker, pick_list, pick_model, save_model_slot};
use crate::cmd::settings::{self, Setting};
use crate::config::{load_config, set_active_profile, write_config, Config, ConfigError};
use crate::install::{agent_available, ensure_tool_installed, resolve_executable, Install};
use crate::key::{mask_api_key, no_key_error, resolve_api_key, resolve_base_url};
use crate::launcher::view::{listing, view};
use crate::launcher::{
    Device, Effect, Facts, Flow, Host, Launcher, Msg, Remote, Screen, Seen, Update, Wake,
};
use crate::parse::{get_string_flag, ParsedArgs};
use crate::term::{self, Caps};

pub(crate) fn run_menu(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<i32, String> {
    let screen = env
        .get(crate::launcher::SCREEN_ENV)
        .and_then(|s| Screen::named(s))
        .unwrap_or(Screen::Home);
    run_launcher(parsed, env, screen)
}

fn env_size(env: &BTreeMap<String, String>, key: &str, default: usize) -> usize {
    env.get(key)
        .and_then(|s| s.trim().parse().ok())
        .filter(|n: &usize| *n > 0)
        .unwrap_or(default)
}

fn window_size(env: &BTreeMap<String, String>) -> (usize, usize) {
    #[cfg(feature = "native")]
    if let Ok((cols, rows)) = crossterm::terminal::size() {
        if cols > 0 && rows > 0 {
            return (cols.into(), rows.into());
        }
    }
    (env_size(env, "COLUMNS", 80), env_size(env, "LINES", 24))
}

pub(crate) fn run_launcher(
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
    screen: Screen,
) -> Result<i32, String> {
    let mut host = LauncherHost {
        parsed,
        env,
        path: config_path(parsed, env),
        cache: Arc::new(Mutex::new(CreditsCache::fresh())),
        seen: 0,
        equivalent: Vec::new(),
        inbox: Arc::new(Mutex::new(Vec::new())),
        login: None,
        login_id: 0,
        wake: Wake::default(),
        tick: 0,
        told: None,
        update_dest: None,
        staged: None,
        update_read: 0,
    };
    let facts = host.gather();
    if tui_wants_dump(parsed, env) {
        let (cols, rows) = (env_size(env, "COLUMNS", 80), env_size(env, "LINES", 24));
        let caps = Caps::detect(env, true, cols, rows);
        print!(
            "{}",
            view(&Launcher::new(facts, screen), &caps, cols, rows).plain()
        );
        return Ok(0);
    }
    if !term::is_interactive() {
        print!("{}", listing(&facts));
        return Ok(0);
    }
    // A long-lived launcher keeps the background check fresh; staging never
    // swaps, so a running agent is undisturbed. The same opt-outs as the
    // startup check apply: auto-update off, CI, `ANYR_NO_UPDATE`, a dev build.
    #[cfg(feature = "native")]
    let _check_ticker = {
        let skip = crate::autoupdate::skip_reason(
            "menu",
            parsed,
            env,
            crate::autoupdate::RunContext::detect(),
        );
        if skip.is_none() {
            host.update_dest = crate::upgrade::install_dest().ok();
        }
        host.update_dest
            .is_some()
            .then(|| crate::autoupdate::spawn_periodic_check(env.clone()))
    };
    crate::config::hold_comment_notice();
    let mut m = Launcher::new(facts, screen);
    let (cols, rows) = window_size(env);
    let caps = Caps::detect(env, true, cols, rows);
    // The driver's wake goes in before the first lookup starts, so its answer
    // ends the driver's sleep.
    #[cfg(feature = "native")]
    if caps.driver == term::Driver::Fullscreen {
        host.set_wake(crate::launcher::live::wake());
    }
    host.warm();
    let code = match caps.driver {
        #[cfg(feature = "native")]
        term::Driver::Fullscreen => crate::launcher::live::run(&mut m, &mut host, env)?,
        _ => crate::launcher::line::run(
            &mut m,
            &mut host,
            caps,
            cols,
            // WHY: a held stdin lock made every prompt the driver's effects
            // open (the key paste, a numbered picker) wait on it for good.
            &mut std::io::BufReader::new(crate::out::WaitingStdin),
            &mut crate::out::Stdout,
        )?,
    };
    for line in &host.equivalent {
        eprintln!("{}", term::dim(line));
    }
    if let Some(note) = crate::config::take_comment_notice() {
        eprintln!("{}", term::dim(&note));
    }
    // A build staged during the session, or while an agent ran, installs on
    // the next start; say so once.
    if let Some(version) = host.staged_version() {
        eprintln!(
            "{}",
            term::dim(&format!("Updated to {version} on next start"))
        );
    }
    Ok(code)
}

struct LauncherHost<'a> {
    parsed: &'a ParsedArgs,
    env: &'a BTreeMap<String, String>,
    path: PathBuf,
    cache: Arc<Mutex<CreditsCache>>,
    /// The cache generation the launcher has seen.
    seen: u64,
    /// The command for each change made, printed on the way out.
    equivalent: Vec<String>,
    /// What the login workers report, each with the number of the login that
    /// sent it, picked up by `poll`.
    inbox: Arc<Mutex<Vec<(u64, Msg)>>>,
    /// The cancel flag of the login in progress.
    login: Option<Arc<AtomicBool>>,
    /// The number of the login in progress. A report from any other number
    /// is from a login the user left, and is dropped.
    login_id: u64,
    /// Ends the driver's sleep when a worker has a report.
    wake: Wake,
    /// The second the last `Tick` named.
    tick: u64,
    /// The failure the last notice told, so a repeat is not told again.
    told: Option<String>,
    /// The install a staged build goes to. None when the updater is off for
    /// this run (see `autoupdate::skip_reason`).
    update_dest: Option<PathBuf>,
    /// The staged version the launcher was last told of.
    staged: Option<String>,
    /// The second the update state was last read, so a wake of the loop does
    /// not read the file again.
    update_read: u64,
}

/// How many seconds pass between two looks at the update state.
const UPDATE_LOOK_SECS: u64 = 3;

/// What a login worker checks before it saves the key.
enum LoginJob {
    /// A device login against `base`, opening a browser when `browser`.
    Device { base: String, browser: bool },
    /// A pasted key.
    Paste(String),
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// `~/…` for a path under the home directory.
fn tilde(path: &Path, env: &BTreeMap<String, String>) -> String {
    let home = ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|k| env.get(*k))
        .find(|h| !h.is_empty());
    // `strip_prefix` matches whole components, so `/home/ab` is not `/home/abc`.
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => path.display().to_string(),
    }
}

/// `text` with the home directory written `~`, wherever it names a path. A
/// notice that wraps an absolute path breaks it mid-word and pushes the list
/// down, and the user knows `~/.anyrouter/config.yaml` on sight.
fn untilde(text: &str, env: &BTreeMap<String, String>) -> String {
    let mut out = text.to_string();
    for key in ["HOME", "USERPROFILE"] {
        let Some(home) = env.get(key).map(|h| h.trim_end_matches(['/', '\\'])) else {
            continue;
        };
        if home.is_empty() {
            continue;
        }
        // Only a whole path component: `/home/ab` is not the start of `/home/abc`.
        let mut next = String::new();
        let mut rest = out.as_str();
        while let Some(at) = rest.find(home) {
            let after = rest[at + home.len()..].chars().next();
            let boundary = after.is_none_or(|c| matches!(c, '/' | '\\') || !c.is_alphanumeric());
            next.push_str(&rest[..at]);
            next.push_str(if boundary { "~" } else { home });
            rest = &rest[at + home.len()..];
        }
        next.push_str(rest);
        out = next;
    }
    out
}

/// What the model picker is titled: the agent it picks for, in the launcher's
/// own words, not the config key.
fn model_title(setting: Option<&Setting>) -> String {
    let agent = |id: &str| crate::agents::agent(id).map_or(id, |a| a.name).to_string();
    match setting {
        Some(Setting::Model(id)) => format!("Model for {}", agent(id)),
        Some(tier @ Setting::ClaudeTier(_)) => {
            let key = tier.key();
            let name = key.rsplit('.').next().unwrap_or_default();
            format!("{} model for {}", capitalized(name), agent("claude"))
        }
        Some(Setting::AgentRole(id, role)) => {
            format!("{} model for {}", capitalized(role.name()), agent(id))
        }
        _ => "Default model".into(),
    }
}

fn capitalized(name: &str) -> String {
    let mut chars = name.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

fn quoted(value: &str) -> String {
    if value.contains(char::is_whitespace) {
        format!("'{value}'")
    } else {
        value.to_string()
    }
}

/// The accounts that hold a key, in config order.
fn keyed_accounts(cfg: &Config) -> Vec<&String> {
    cfg.profiles
        .iter()
        .filter(|(_, p)| has_key(p))
        .map(|(name, _)| name)
        .collect()
}

fn has_key(p: &crate::config::Profile) -> bool {
    p.api_key.as_deref().is_some_and(|k| !k.trim().is_empty())
}

impl LauncherHost<'_> {
    /// The config file, or an empty config when there is none yet. A file
    /// that cannot be read is an error, never an empty config: every write
    /// would replace it.
    fn config(&self) -> Result<Config, ConfigError> {
        Ok(load_config(&self.path)?.unwrap_or_default())
    }

    fn bin(&self) -> String {
        crate::help::invoked_bin()
    }

    fn key_and_base(&self, cfg: &Config) -> Result<(Option<String>, String), String> {
        let profile = cfg.profiles.get(&cfg.active_profile);
        Ok((
            resolve_api_key(&self.parsed.flags, self.env, profile),
            resolve_base_url(&self.parsed.flags, profile)?,
        ))
    }

    fn gather(&self) -> Facts {
        let (cfg, broken) = match self.config() {
            Ok(cfg) => (cfg, None),
            Err(e) => (
                Config::default(),
                Some(format!("{}: {}", tilde(&self.path, self.env), e.detail)),
            ),
        };
        let (key, base_url, broken) = match self.key_and_base(&cfg) {
            Ok((key, base)) => (key, base, broken),
            Err(e) => (None, String::new(), Some(crate::exit::classify(&e).1)),
        };
        // WHY: an agent launches with its own account's key, so the active
        // account's key says nothing about whether it can start.
        let ready = crate::agents::IDS
            .iter()
            .copied()
            .filter(|id| {
                broken.is_none()
                    && crate::key::resolve_launch_key(&self.parsed.flags, self.env, Some(&cfg), id)
                        .is_some()
            })
            .collect();
        let seen = Seen {
            key,
            base_url,
            config_error: broken,
            update_off_by: crate::autoupdate::env_disabled_by(self.env),
            identities: crate::identity::Store::read(&self.path),
            ready,
            config_path: tilde(&self.path, self.env),
            bin: self.bin(),
            preferred: cfg.preferred_agent(get_string_flag(&self.parsed.flags, "tool").as_deref()),
        };
        let installed = |a: &'static Agent| {
            let command = tool_command_for(&self.path, a.id);
            if !agent_available(a.id, &command, self.env) {
                return None;
            }
            let found = self
                .env
                .get(a.path_env)
                .filter(|p| !p.trim().is_empty())
                .cloned()
                .or_else(|| resolve_executable(&command))
                .unwrap_or(command);
            Some(tilde(Path::new(&found), self.env))
        };
        Facts::gather(&cfg, seen, &installed)
    }

    /// Start the lookups the screens fill in later, so the first frame never
    /// waits for the network.
    fn warm(&mut self) {
        #[cfg(feature = "native")]
        {
            // A broken config names no gateway, so ask none.
            let Ok(cfg) = self.config() else { return };
            let Ok((key, base)) = self.key_and_base(&cfg) else {
                return;
            };
            crate::cmd::models::warm_picker_catalog(self.path.parent(), base, key, self.env);
            self.kick();
        }
    }

    /// Look the account up again from nothing, for a new account.
    fn kick(&mut self) {
        self.kick_from(true);
    }

    /// Look the account up again for the same account: what the cache holds
    /// stays until the new answer, so a failed lookup keeps the last good one.
    fn kick_again(&mut self) {
        self.kick_from(false);
    }

    fn kick_from(&mut self, forget: bool) {
        #[cfg(feature = "native")]
        {
            let Ok(cfg) = self.config() else { return };
            let Ok((key, base)) = self.key_and_base(&cfg) else {
                return;
            };
            if forget {
                self.told = None;
            }
            let remember = (self.path.clone(), cfg.active_profile.clone());
            self.seen = crate::cmd::dispatch::kick_credits_refresh(
                &self.cache,
                base,
                key,
                remember,
                forget,
                self.wake.clone(),
            );
        }
        #[cfg(not(feature = "native"))]
        let _ = forget;
    }

    /// Remember a change made this session, for the recap on the way out.
    /// The same command twice in a row is one change.
    fn record(&mut self, line: String) {
        if self.equivalent.last() != Some(&line) {
            self.equivalent.push(line);
        }
    }

    fn set(&mut self, setting: &Setting, value: Option<&str>) -> Result<Vec<Msg>, String> {
        let mut cfg = self.config()?;
        let before = settings::get(&cfg, setting);
        settings::set(&mut cfg, &setting.key(), setting, value)?;
        write_config(&cfg, &self.path)?;
        // WHY: a save that changed nothing is not a change to repeat.
        if settings::get(&cfg, setting) != before {
            let bin = self.bin();
            self.record(match value {
                Some(v) => format!("{bin} config set {} {}", setting.key(), quoted(v)),
                None => format!("{bin} config unset {}", setting.key()),
            });
        }
        Ok(Vec::new())
    }

    fn pick_model(&mut self, setting: Option<Setting>) -> Result<Vec<Msg>, String> {
        let cfg = self.config()?;
        let (key, base) = self.key_and_base(&cfg)?;
        let models = models_for_picker(self.path.parent(), &base, key.as_deref(), self.env);
        let shared = cfg
            .profiles
            .get(&cfg.active_profile)
            .map(|p| p.default_model().to_string());
        let current = setting
            .as_ref()
            .and_then(|s| settings::get(&cfg, s))
            .or(shared);
        let id = pick_model(&models, current.as_deref(), &model_title(setting.as_ref()))?;
        match setting {
            Some(s) => self.set(&s, Some(&id)),
            None => {
                let same = current.as_deref() == Some(id.as_str());
                save_model_slot(Some(cfg), &self.path, "default", &id)?;
                if !same {
                    self.record(format!("{} models use {id}", self.bin()));
                }
                Ok(Vec::new())
            }
        }
    }

    /// Ask the gateway on a worker, so the screen stays live meanwhile. A
    /// driver that no worker can wake (typed lines) waits for the answer.
    fn suggest_team(&mut self, agent: &'static Agent) -> Result<Vec<Msg>, String> {
        let (key, base) = self.key_and_base(&self.config()?)?;
        let ask = move || match crate::team::suggest(agent.id, &base, key.as_deref()) {
            Ok(team) => Msg::Suggested(agent, team),
            Err(why) => Msg::Notice(why),
        };
        if !self.wake.is_armed() {
            return Ok(vec![ask()]);
        }
        let (inbox, wake, id) = (self.inbox.clone(), self.wake.clone(), self.login_id);
        std::thread::spawn(move || {
            let msg = ask();
            if let Ok(mut queue) = inbox.lock() {
                queue.push((id, msg));
            }
            wake.ring();
        });
        Ok(Vec::new())
    }

    fn pick_account(&mut self, agent: &Agent) -> Result<Vec<Msg>, String> {
        let cfg = self.config()?;
        // WHY: an agent bound to an account with no key could not launch, and
        // would sign in the wrong account.
        let names = keyed_accounts(&cfg);
        if names.is_empty() {
            return Err(no_key_error());
        }
        let current = settings::get(&cfg, &Setting::Account(agent.id.into()))
            .unwrap_or_else(|| cfg.active_profile.clone());
        let rows = self.gather().accounts;
        let labels: Vec<String> = names
            .iter()
            .map(|n| {
                rows.iter().find(|a| &a.name == *n).map_or_else(
                    || {
                        let key = mask_api_key(cfg.profiles[*n].api_key.as_deref());
                        format!("{n} · {key}")
                    },
                    |a| a.label(),
                )
            })
            .collect();
        let idx = pick_list(
            &format!("Account for {}", agent.id),
            &["applies only to this agent".into()],
            &labels,
            names.iter().position(|n| **n == current),
        )?;
        let chosen = names[idx].clone();
        self.set(&Setting::Account(agent.id.into()), Some(&chosen))
    }

    fn install(&mut self, agent: &Agent) -> Result<Vec<Msg>, String> {
        let command = tool_command_for(&self.path, agent.id);
        let resolved = ensure_tool_installed(agent.id, &command, Install::Yes)?;
        persist_tool_command(&self.path, agent.id, &resolved)?;
        self.record(format!("{} agents install {}", self.bin(), agent.id));
        Ok(vec![Msg::Notice(format!(
            "Installed {} at {resolved}",
            agent.id
        ))])
    }

    fn switch_account(&mut self, name: &str) -> Result<Vec<Msg>, String> {
        let before = self.config()?.active_profile;
        let cfg = set_active_profile(self.config()?, name)?;
        write_config(&cfg, &self.path)?;
        if cfg.active_profile != before {
            self.record(format!("{} account use {name}", self.bin()));
        }
        self.kick();
        Ok(vec![
            Msg::Identity(Remote::Loading),
            Msg::Credits(Remote::Loading),
        ])
    }

    /// Remove `name`'s key and say so. The active account that loses its key
    /// hands over to one that still has a key, so the launcher is not left
    /// signed out with a working account beside it.
    fn logout(&mut self, name: &str) -> Result<Vec<Msg>, String> {
        let cfg = self.config()?;
        let was_active = cfg.active_profile == name;
        let bin = self.bin();
        if crate::cmd::account::clear_keys(&self.path, Some(name.to_string()))?.is_none() {
            return Ok(vec![Msg::Notice(format!(
                "\"{name}\" has no key to remove."
            ))]);
        }
        // WHY: a bare `logout` removes the active account's key, so the
        // printed command must name any other account.
        let mut equivalent = if was_active {
            format!("{bin} logout")
        } else {
            format!("{bin} logout --profile {name}")
        };
        let mut notice = format!("Logged out of \"{name}\".");
        if was_active {
            let next = self.config()?;
            let other = next
                .profiles
                .iter()
                .find(|(n, p)| n.as_str() != name && has_key(p))
                .map(|(n, _)| n.clone());
            if let Some(other) = other {
                write_config(&set_active_profile(next, &other)?, &self.path)?;
                equivalent = format!("{equivalent} && {bin} account use {other}");
                notice = format!("Logged out of \"{name}\". Now using \"{other}\".");
            }
            // The lookups were for the account that left.
            self.kick();
        }
        self.record(equivalent);
        let mut msgs = vec![Msg::Notice(notice)];
        if was_active {
            msgs.extend([
                Msg::Identity(Remote::Loading),
                Msg::Credits(Remote::Loading),
            ]);
        }
        Ok(msgs)
    }

    fn remove_account(&mut self, name: &str) -> Result<Vec<Msg>, String> {
        let mut cfg = self.config()?;
        let bin = self.bin();
        // Never leave the active account behind a removal.
        let was_active = cfg.active_profile == name;
        if was_active {
            let other = cfg
                .profiles
                .iter()
                .filter(|(n, _)| n.as_str() != name)
                .max_by_key(|(_, p)| has_key(p))
                .map(|(n, _)| n.clone())
                .ok_or_else(|| format!("\"{name}\" is your only account."))?;
            cfg = set_active_profile(cfg, &other)?;
        }
        let unbound = crate::cmd::account::remove_account(&mut cfg, name)?;
        write_config(&cfg, &self.path)?;
        self.record(format!("{bin} account remove {name}"));
        let mut notice = format!("Removed \"{name}\".");
        if !unbound.is_empty() {
            notice = format!(
                "{notice} {} now use the active account.",
                unbound.join(", ")
            );
        }
        let mut msgs = vec![Msg::Notice(notice)];
        if was_active {
            self.kick();
            msgs.extend([
                Msg::Identity(Remote::Loading),
                Msg::Credits(Remote::Loading),
            ]);
        }
        Ok(msgs)
    }

    fn edit_config(&mut self) -> Result<Vec<Msg>, String> {
        #[cfg(feature = "native")]
        {
            use crate::cmd::config_file::{edit_file, Os};
            let (changed, _) = edit_file(&self.path, self.env, Os::current())?;
            if changed {
                self.record(format!("{} config edit", self.bin()));
            }
            let shown = tilde(&self.path, self.env);
            // WHY: quitting the editor without a change saved nothing.
            Ok(vec![Msg::Notice(if changed {
                format!("Saved {shown}")
            } else {
                format!("No changes to {shown}")
            })])
        }
        #[cfg(not(feature = "native"))]
        Err(format!("Edit {} in your editor.", self.path.display()))
    }

    /// A device login on the gateway the config names. A config that cannot
    /// be read names none, and the login would go to production, so the
    /// login screen says why it did not start.
    fn start_login(
        &mut self,
        account: Option<String>,
        agent: Option<&'static Agent>,
    ) -> Result<Vec<Msg>, String> {
        let cfg = match self.config() {
            Ok(cfg) => cfg,
            Err(e) => return Ok(vec![Msg::DeviceDone(Err(e.to_string()))]),
        };
        let base = match self.key_and_base(&cfg) {
            Ok((_, base)) => base,
            Err(e) => return Ok(vec![Msg::DeviceDone(Err(crate::exit::classify(&e).1))]),
        };
        let browser = crate::auth::browser_likely_available(self.env);
        self.login_worker(LoginJob::Device { base, browser }, account, agent);
        Ok(Vec::new())
    }

    fn cancel_login(&mut self) {
        if let Some(cancel) = self.login.take() {
            cancel.store(true, Ordering::SeqCst);
        }
        // WHY: a report the worker queued before the flag was set is still in
        // the inbox; it must not read as the next login's.
        self.login_id += 1;
    }

    /// Run a login `job` for `account` on a worker, replacing any login in
    /// progress. The worker reports through `inbox` unless it was cancelled.
    /// `agent` is the one the user is signing in to launch.
    fn login_worker(
        &mut self,
        job: LoginJob,
        account: Option<String>,
        agent: Option<&'static Agent>,
    ) {
        self.cancel_login();
        let (cancel, id) = (Arc::new(AtomicBool::new(false)), self.login_id);
        self.login = Some(cancel.clone());
        let (inbox, parsed, env) = (self.inbox.clone(), self.parsed.clone(), self.env.clone());
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            let send = |msg: Msg| {
                if !cancel.load(Ordering::SeqCst) {
                    if let Ok(mut queue) = inbox.lock() {
                        queue.push((id, msg));
                    }
                    wake.ring();
                }
            };
            let key = match job {
                LoginJob::Paste(key) => Ok(key),
                LoginJob::Device { base, browser } => crate::auth::start_device_flow(&base, None)
                    .and_then(|start| {
                        let opened =
                            browser && crate::auth::open_url_detached(&start.verification_uri);
                        send(Msg::DeviceStarted(Device {
                            uri: start.verification_uri.clone(),
                            code: start.user_code.clone(),
                            opened,
                            expires_at: unix_now() + start.expires_in,
                        }));
                        crate::auth::poll_device_token(&base, &start, Some(&cancel))
                            .map(|token| token.api_key)
                    }),
            };
            let done = key
                .and_then(|key| {
                    save_login_unless(
                        &parsed,
                        &env,
                        &key,
                        account.as_deref(),
                        agent.map(|a| a.id),
                        &|| cancel.load(Ordering::SeqCst),
                    )
                })
                .map(|saved| saved.account);
            send(Msg::DeviceDone(done));
        });
    }

    fn open(&mut self, target: &str, what: &str) -> Vec<Msg> {
        let note = if crate::auth::open_url_detached(target) {
            format!("Opened {what}.")
        } else {
            format!("No opener worked here. Open {target} yourself.")
        };
        vec![Msg::Notice(note)]
    }
}

impl Host for LauncherHost<'_> {
    fn run(&mut self, effect: Effect) -> Result<Flow, String> {
        let done = match effect {
            Effect::Launch(agent) => {
                // Apply a build staged since the launcher started, so this
                // launch is the "next anyr claude" that installs it.
                #[cfg(feature = "native")]
                crate::autoupdate::on_startup(agent.id, self.parsed, self.env);
                let code = run_launch(agent.id, self.parsed, self.env)?;
                self.record(format!("{} {}", self.bin(), agent.id));
                return Ok(Flow::Exit(code));
            }
            Effect::Install(agent) => self.install(agent),
            Effect::PickModel(setting) => self.pick_model(setting),
            Effect::PickAccount(agent) => self.pick_account(agent),
            Effect::SuggestTeam(agent) => self.suggest_team(agent),
            Effect::SetTeam(agent, team) => team.members().try_fold(Vec::new(), |_, (role, id)| {
                self.set(&Setting::AgentRole(agent.id.into(), role), Some(id))
            }),
            Effect::Set(setting, value) => self.set(&setting, value.as_deref()),
            Effect::SwitchAccount(name) => self.switch_account(&name),
            Effect::StartLogin { account, agent } => self.start_login(account, agent),
            Effect::CancelLogin => {
                self.cancel_login();
                Ok(Vec::new())
            }
            Effect::PasteKey {
                key,
                account,
                agent,
            } => {
                self.login_worker(LoginJob::Paste(key), account, agent);
                Ok(Vec::new())
            }
            Effect::Logout(name) => self.logout(&name),
            Effect::RemoveAccount(name) => self.remove_account(&name),
            Effect::Refresh => {
                self.kick_again();
                Ok(Vec::new())
            }
            Effect::EditConfig => self.edit_config(),
            Effect::OpenConfig if !self.path.exists() => Err(format!(
                "{} does not exist yet. Press e to create it in your editor.",
                tilde(&self.path, self.env)
            )),
            Effect::OpenConfig => {
                let shown = self.path.display().to_string();
                Ok(self.open(&shown, "the config file"))
            }
            Effect::OpenDashboard => {
                Ok(self.open(crate::cmd::status::DASHBOARD_URL, "the dashboard"))
            }
            Effect::None | Effect::Quit => Ok(Vec::new()),
            Effect::Restart(screen) => return self.restart(screen),
        };
        let mut msgs = vec![Msg::Reloaded(self.gather())];
        match done {
            Ok(more) => msgs.extend(more),
            Err(err) if err == "Cancelled." => {}
            Err(err) => msgs.push(Msg::Notice(untilde(
                &crate::exit::classify(&err).1,
                self.env,
            ))),
        }
        Ok(Flow::Continue(msgs))
    }

    fn poll(&mut self) -> Vec<Msg> {
        let mut msgs = Vec::new();
        let now = unix_now();
        // The clock is shown only while a login waits for approval; any other
        // second would repaint a screen nobody changed.
        if self.login.is_some() && now != self.tick {
            self.tick = now;
            msgs.push(Msg::Tick(now));
        }
        let reports: Vec<(u64, Msg)> = self
            .inbox
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for (id, msg) in reports {
            if id != self.login_id {
                continue;
            }
            let signed_in = match &msg {
                Msg::DeviceDone(Ok(account)) => Some(account.clone()),
                _ => None,
            };
            if matches!(msg, Msg::DeviceDone(_)) {
                self.login = None;
            }
            msgs.push(msg);
            if let Some(account) = signed_in {
                self.record(format!("{} login", self.bin()));
                // An agent's own account can sign in while another stays
                // active; the header's account did not change, so it is not
                // looked up again.
                if self.config().is_ok_and(|c| c.active_profile == account) {
                    self.kick();
                    msgs.extend([
                        Msg::Reloaded(self.gather()),
                        Msg::Identity(Remote::Loading),
                        Msg::Credits(Remote::Loading),
                    ]);
                } else {
                    msgs.push(Msg::Reloaded(self.gather()));
                }
            }
        }
        msgs.extend(self.update_report());
        msgs.extend(self.credits_report());
        msgs
    }

    fn wait(&self) -> std::time::Duration {
        use std::time::Duration;
        if !self.wake.is_armed() {
            // Nothing ends the sleep but a key, so look often while a reply
            // is due.
            let reply_due = self.login.is_some()
                || crate::cmd::dispatch::lookups_running()
                || self.cache.lock().is_ok_and(|c| c.gen > self.seen);
            return if reply_due {
                Duration::from_millis(50)
            } else {
                IDLE_WAIT
            };
        }
        // A key or a worker's report ends any wait at once (see `set_wake`).
        // What comes by the clock: the second a waiting login shows, and the
        // staged-build check.
        if self.login.is_some() {
            LOGIN_WAIT
        } else {
            IDLE_WAIT
        }
    }

    fn set_wake(&mut self, wake: Wake) {
        self.wake = wake;
    }
}

/// How long an idle launcher sleeps between looks at its workers. Workers
/// ring the driver when they report, so this is the longest a clock-driven
/// change (a staged build) waits to show.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
const IDLE_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// While a login waits for approval the screen counts seconds, so the loop
/// looks a few times a second to land each one on time.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
const LOGIN_WAIT: std::time::Duration = std::time::Duration::from_millis(250);

/// The notice for an account lookup that failed. `why` may still carry an
/// exit-code tag; it is stripped here, where it becomes text for the screen.
fn account_notice(why: &str, base: &str) -> String {
    use crate::http::{BUSY, UNREACHABLE};
    let why = crate::exit::classify(why).1;
    let host = crate::cmd::models::gateway_host(base);
    // A proxy anyr could not use, or one that turned the request down, is the
    // reason; "check your connection" would send the user the wrong way.
    let proxy = crate::http::ignored_proxy_in(&why).map(|note| format!(" {note}."));
    if why.contains(crate::http::KEY_REJECTED) {
        "Key rejected, press l to sign in again.".to_string()
    } else if why.starts_with(BUSY) {
        why
    } else if let Some(refusal) = crate::http::proxy_refusal_in(&why) {
        format!("Could not reach {host}: {refusal}.")
    } else if why.to_ascii_lowercase().contains("timed out") {
        let secs = crate::cmd::dispatch::LOOKUP_DEADLINE.as_secs();
        let proxy = proxy.unwrap_or_default();
        format!("Timed out after {secs}s reaching {host}.{proxy}")
    } else if why.starts_with(UNREACHABLE) {
        let proxy = proxy.unwrap_or_default();
        format!("Could not reach {host}.{proxy} Check your connection.")
    } else {
        format!("Could not load your account from {base}: {why}")
    }
}

impl LauncherHost<'_> {
    /// The version staged beside the binary and ready to install, when the
    /// updater is on.
    fn staged_version(&self) -> Option<String> {
        let dest = self.update_dest.as_ref()?;
        crate::autoupdate::staged_version(
            &crate::autoupdate::UpdateState::load(self.env),
            dest,
            crate::upgrade::configured_channel(self.env),
        )
    }

    /// Tell the launcher when a build gets staged, or the staged one goes
    /// away. Reads the state file, never the network, and only every few
    /// seconds.
    fn update_report(&mut self) -> Option<Msg> {
        self.update_dest.as_ref()?;
        let now = unix_now();
        if now.saturating_sub(self.update_read) < UPDATE_LOOK_SECS {
            return None;
        }
        self.update_read = now;
        let staged = self.staged_version();
        if staged == self.staged {
            return None;
        }
        self.staged = staged.clone();
        Some(Msg::Update(match staged {
            Some(version) => Update::Ready { version },
            None => Update::Idle,
        }))
    }

    /// Swap in the staged build and start it where the user was, with the
    /// same arguments and environment. The terminal is already restored. The
    /// old version keeps running when anything fails.
    fn restart(&mut self, screen: Screen) -> Result<Flow, String> {
        #[cfg(feature = "native")]
        let run = crate::autoupdate::run_in_place;
        #[cfg(not(feature = "native"))]
        let run = |_: std::process::Command| Err("this build cannot restart".to_string());
        self.restart_with(screen, std::env::args_os().skip(1).collect(), run)
    }

    /// `restart`, with the arguments to start again with and the way to
    /// start them, so a test can see both without replacing its process.
    fn restart_with(
        &mut self,
        screen: Screen,
        args: Vec<std::ffi::OsString>,
        run: impl FnOnce(std::process::Command) -> Result<i32, String>,
    ) -> Result<Flow, String> {
        let failed =
            |reason: String| Ok(Flow::Continue(vec![Msg::Update(Update::Failed { reason })]));
        #[cfg(feature = "native")]
        {
            let Some(dest) = self.update_dest.clone() else {
                return failed("this install cannot update itself".into());
            };
            let mut state = crate::autoupdate::UpdateState::load(self.env);
            // WHY: the checks below can take seconds on a slow disk or a
            // scanned exe, and the screen is already gone.
            if let Some(version) = &self.staged {
                println!("Updating to {version}…");
            }
            let version = match crate::autoupdate::apply_staged(self.env, &dest, &mut state) {
                None => {
                    let wait = "An update is still being written. Press U again in a moment.";
                    return Ok(Flow::Continue(vec![Msg::Notice(wait.into())]));
                }
                Some(Err(err)) => {
                    self.staged = None;
                    return failed(err);
                }
                Some(Ok(None)) => {
                    self.staged = None;
                    return failed("the staged build is gone; it will be fetched again".into());
                }
                Some(Ok(Some(version))) => version,
            };
            self.staged = None;
            let cmd = crate::autoupdate::relaunch_command(&dest, args, &screen.name());
            match run(cmd) {
                Ok(code) => Ok(Flow::Exit(code)),
                Err(err) => failed(format!(
                    "anyr {version} is installed but did not start: {err}. Run anyr again to use it."
                )),
            }
        }
        #[cfg(not(feature = "native"))]
        {
            let _ = (screen, args, run);
            failed("this build cannot update itself".into())
        }
    }

    fn credits_report(&mut self) -> Vec<Msg> {
        let Ok(cache) = self.cache.lock() else {
            return Vec::new();
        };
        if cache.gen <= self.seen {
            return Vec::new();
        }
        self.seen = cache.gen;
        let (identity, credits) = (cache.me.remote(), cache.value.remote());
        let today = cache.today.fresh().cloned();
        let learned = cache.me.fresh().is_some();
        // An older gateway without /v1/me still answers credits; that is not
        // worth a notice. No credits is.
        let why = cache.value.failure().map(str::to_string);
        drop(cache);
        let mut msgs = vec![
            Msg::Identity(identity),
            Msg::Credits(credits),
            Msg::Today(today),
        ];
        // WHY: who the account is now sits in the identity cache; the screens
        // read it from the facts.
        if learned {
            msgs.push(Msg::Reloaded(self.gather()));
        }
        // WHY: "unavailable" alone cannot tell a bad key from an unreachable
        // gateway; say which gateway and why, once.
        match why {
            None => self.told = None,
            Some(why) if self.told.as_deref() == Some(&why) => {}
            Some(why) => {
                // An unreadable file already shows its own notice on every screen.
                if let Some(Ok((_, base))) = self.config().ok().map(|cfg| self.key_and_base(&cfg)) {
                    msgs.push(Msg::Notice(account_notice(&why, &base)));
                    self.told = Some(why);
                }
            }
        }
        msgs
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::update;

    #[test]
    fn a_notice_shows_the_home_directory_as_a_tilde() {
        // WHY: an absolute path wrapped mid-word and pushed the list down.
        let env = BTreeMap::from([("HOME".to_string(), "/home/ab".to_string())]);
        assert_eq!(
            untilde(
                "Could not write /home/ab/.anyrouter/config.yaml: denied",
                &env
            ),
            "Could not write ~/.anyrouter/config.yaml: denied"
        );
        assert_eq!(
            untilde("/home/abc/x and /home/ab", &env),
            "/home/abc/x and ~",
            "only whole path components"
        );
        assert_eq!(untilde("no path here", &env), "no path here");
    }

    #[test]
    fn a_failed_lookup_reads_as_a_sentence_with_no_exit_code_in_front() {
        let base = "https://anyrouter.dev/api";
        // WHY: the credits lookup returns its error tagged with an exit code;
        // the tag showed up on screen as a stray "1" before the message.
        let busy = crate::exit::tag(1, "AnyRouter is busy right now (HTTP 503).");
        let scope = crate::http::scope_error("credits");
        for (why, want) in [
            (busy, "AnyRouter is busy right now (HTTP 503).".to_string()),
            (
                "Could not reach AnyRouter: https://anyrouter.dev/api/v1/me: could not connect"
                    .to_string(),
                "Could not reach anyrouter.dev. Check your connection.".to_string(),
            ),
            (
                "Could not reach AnyRouter: https://anyrouter.dev/api/v1/me: timed out".to_string(),
                "Timed out after 8s reaching anyrouter.dev.".to_string(),
            ),
            // WHY: a proxy anyr could not use looked like a dead network, with
            // no word of the proxy.
            (
                "Could not reach AnyRouter: https://anyrouter.dev/api/v1/me: timed out (HTTPS_PROXY=socks5://127.0.0.1:1080 is not supported; anyr went direct)".to_string(),
                "Timed out after 8s reaching anyrouter.dev. HTTPS_PROXY=socks5://127.0.0.1:1080 is not supported; anyr went direct.".to_string(),
            ),
            (
                "Could not reach AnyRouter: https://anyrouter.dev/api/v1/me: could not connect (all_proxy=https://p:1 is not supported; anyr went direct)".to_string(),
                "Could not reach anyrouter.dev. all_proxy=https://p:1 is not supported; anyr went direct. Check your connection.".to_string(),
            ),
            (
                "Could not reach AnyRouter: http://x/api/v1/me: the proxy http://p:8080 (HTTP_PROXY) answered 502, not the gateway".to_string(),
                "Could not reach anyrouter.dev: the proxy http://p:8080 (HTTP_PROXY) answered 502, not the gateway.".to_string(),
            ),
            (
                scope.clone(),
                format!(
                    "Could not load your account from {base}: {}",
                    crate::exit::classify(&scope).1
                ),
            ),
        ] {
            let notice = account_notice(&why, base);
            assert_eq!(notice, want);
            assert!(!notice.contains('\u{1}'), "{notice:?}");
            assert!(
                !notice.starts_with(|c: char| c.is_ascii_digit()),
                "{notice:?}"
            );
        }
    }

    #[test]
    fn a_login_over_an_unreadable_config_fails_on_screen_and_asks_no_gateway() {
        // WHY: without a config there is no gateway to name, and the login
        // would go to production. The login screen must say why, not wait.
        let dir = crate::test_dir::TestDir::new("anyr-menu-broken");
        let path = dir.join("config.yaml");
        std::fs::write(&path, "profiles: [\n").unwrap();
        let (parsed, env) = (ParsedArgs::default(), BTreeMap::new());
        let mut host = LauncherHost {
            parsed: &parsed,
            env: &env,
            path: path.clone(),
            cache: Arc::new(Mutex::new(CreditsCache::fresh())),
            seen: 0,
            equivalent: Vec::new(),
            inbox: Arc::new(Mutex::new(Vec::new())),
            login: None,
            login_id: 0,
            wake: Wake::default(),
            tick: 0,
            told: None,
            update_dest: None,
            staged: None,
            update_read: 0,
        };
        let msgs = host.start_login(None, None).unwrap();
        assert!(host.login.is_none(), "no worker was started");
        match msgs.as_slice() {
            [Msg::DeviceDone(Err(why))] => assert!(why.contains("line 1"), "{why}"),
            other => panic!("{other:?}"),
        }
    }

    fn host_at<'a>(
        parsed: &'a ParsedArgs,
        env: &'a BTreeMap<String, String>,
        path: PathBuf,
    ) -> LauncherHost<'a> {
        LauncherHost {
            parsed,
            env,
            path,
            cache: Arc::new(Mutex::new(CreditsCache::fresh())),
            seen: 0,
            equivalent: Vec::new(),
            inbox: Arc::new(Mutex::new(Vec::new())),
            login: None,
            login_id: 0,
            wake: Wake::default(),
            tick: 0,
            told: None,
            update_dest: None,
            staged: None,
            update_read: 0,
        }
    }

    /// A temp home with `config` in it, and the env that points at it.
    fn home(tag: &str, config: &str) -> (crate::test_dir::TestDir, BTreeMap<String, String>) {
        let dir = crate::test_dir::TestDir::new(&format!("anyr-menu-{tag}"));
        std::fs::write(dir.join("config.yaml"), config).unwrap();
        let env = BTreeMap::from([("ANYROUTER_HOME".to_string(), dir.display().to_string())]);
        (dir, env)
    }

    /// A gateway whose every reply waits `delay_ms` for the key that asked:
    /// `/v1/me` and `/v1/credits` answer with that key's balance, and every
    /// other path is a 404. Keys it does not know are refused with a 401.
    #[cfg(feature = "native")]
    fn gateway(accounts: &[(&'static str, f64, u64)]) -> String {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}/api", listener.local_addr().unwrap());
        let accounts = accounts.to_vec();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let accounts = accounts.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line);
                    let path = line.split_whitespace().nth(1).unwrap_or("").to_string();
                    let mut auth = String::new();
                    loop {
                        let mut h = String::new();
                        if reader.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                            break;
                        }
                        if let Some(v) = h.to_ascii_lowercase().strip_prefix("authorization:") {
                            auth = v.trim().trim_start_matches("bearer ").to_string();
                        }
                    }
                    let known = accounts
                        .iter()
                        .find(|(k, _, _)| k.to_ascii_lowercase() == auth);
                    let (status, body) = match (known, path.as_str()) {
                        (None, _) => (401, "{}".to_string()),
                        (Some((_, balance, delay)), "/api/v1/me" | "/api/v1/credits") => {
                            std::thread::sleep(std::time::Duration::from_millis(*delay));
                            (
                                200,
                                format!(r#"{{"balance":{balance},"email":"{auth}@example.com"}}"#),
                            )
                        }
                        _ => (404, "{}".to_string()),
                    };
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                });
            }
        });
        base
    }

    /// What the launcher shows for `msgs`, on the Account screen.
    #[cfg(feature = "native")]
    fn account_screen(host: &LauncherHost, msgs: Vec<Msg>) -> String {
        let mut m = Launcher::new(host.gather(), Screen::Account);
        for msg in msgs {
            update(&mut m, msg);
        }
        let caps = Caps::detect(&BTreeMap::new(), true, 100, 30);
        view(&m, &caps, 100, 30).plain()
    }

    #[cfg(feature = "native")]
    fn wait_for(host: &mut LauncherHost, mut done: impl FnMut(&[Msg]) -> bool) -> Vec<Msg> {
        let mut all = Vec::new();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < until {
            all.extend(host.poll());
            if done(&all) {
                return all;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("no answer in time: {all:?}");
    }

    #[test]
    #[cfg(feature = "native")]
    fn a_slow_answer_for_the_account_the_user_left_never_shows_as_the_new_one() {
        // WHY: alice's lookup was still out when the user switched to bob;
        // when it came back, the header and Account showed alice's name and
        // balance on bob until a manual refresh.
        let base = gateway(&[
            ("sk-ar-v1-alice", 11.11, 400),
            ("sk-ar-v1-bob", 99.99, 1200),
        ]);
        let (dir, env) = home(
            "wrong-account",
            &format!(
                "active_profile: alice\nprofiles:\n  alice:\n    api_key: sk-ar-v1-alice\n    base_url: {base}\n  bob:\n    api_key: sk-ar-v1-bob\n    base_url: {base}\n"
            ),
        );
        let parsed = ParsedArgs::default();
        let mut host = host_at(&parsed, &env, dir.join("config.yaml"));
        host.kick();
        let mut msgs = host.switch_account("bob").unwrap();
        // Alice's answer comes first, while bob's is still out.
        std::thread::sleep(std::time::Duration::from_millis(800));
        msgs.extend(host.poll());
        let early = account_screen(&host, msgs.clone());
        assert!(!early.contains("$11.11"), "{early}");
        msgs.extend(wait_for(&mut host, |m| {
            m.iter()
                .any(|m| matches!(m, Msg::Credits(Remote::Ready(s)) if s == "$99.99"))
        }));
        let screen = account_screen(&host, msgs);
        assert!(screen.contains("$99.99"), "{screen}");
        assert!(!screen.contains("$11.11"), "{screen}");
    }

    #[test]
    #[cfg(feature = "native")]
    fn a_login_the_user_backed_out_of_saves_no_key() {
        // WHY: Esc during the key check left the screen saying "not signed
        // in", and seconds later the key was in config.yaml.
        let base = gateway(&[("sk-ar-v1-pasted", 1.0, 700)]);
        let before = format!(
            "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-old\n    base_url: {base}\n"
        );
        let (dir, env) = home("cancelled-login", &before);
        let parsed = ParsedArgs::default();
        let mut host = host_at(&parsed, &env, dir.join("config.yaml"));
        host.login_worker(LoginJob::Paste("sk-ar-v1-pasted".into()), None, None);
        std::thread::sleep(std::time::Duration::from_millis(150));
        host.cancel_login();
        std::thread::sleep(std::time::Duration::from_millis(1200));
        assert_eq!(
            std::fs::read_to_string(dir.join("config.yaml")).unwrap(),
            before,
            "the key was saved after the cancel"
        );
        assert!(host.poll().iter().all(|m| !matches!(m, Msg::DeviceDone(_))));
        // Left alone, the same login saves.
        host.login_worker(LoginJob::Paste("sk-ar-v1-pasted".into()), None, None);
        let done = wait_for(&mut host, |m| {
            m.iter().any(|m| matches!(m, Msg::DeviceDone(_)))
        });
        assert!(
            done.iter().any(|m| matches!(m, Msg::DeviceDone(Ok(_)))),
            "{done:?}"
        );
        assert!(std::fs::read_to_string(dir.join("config.yaml"))
            .unwrap()
            .contains("sk-ar-v1-pasted"));
        // The sign-in caches who it is a moment after it reports done; wait
        // for that write so it cannot land in the directory after it is gone.
        let cache = dir.join("identity-cache.json");
        for _ in 0..200 {
            if cache.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    #[cfg(feature = "native")]
    fn a_report_from_a_login_the_user_left_does_not_land_on_the_next_one() {
        // WHY: the first login's "signed in" was still in the inbox when the
        // user started another; it reached the new login's screen as done and
        // cleared its cancel handle, so Esc could no longer stop it.
        let base = gateway(&[("sk-ar-v1-first", 1.0, 0), ("sk-ar-v1-second", 1.0, 700)]);
        let (dir, env) = home(
            "stale-login",
            &format!(
                "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-old\n    base_url: {base}\n"
            ),
        );
        let parsed = ParsedArgs::default();
        let mut host = host_at(&parsed, &env, dir.join("config.yaml"));
        host.login_worker(LoginJob::Paste("sk-ar-v1-first".into()), None, None);
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while host.inbox.lock().unwrap().is_empty() {
            assert!(
                std::time::Instant::now() < until,
                "the first login never reported"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        host.login_worker(
            LoginJob::Paste("sk-ar-v1-second".into()),
            Some("second".into()),
            None,
        );
        let msgs = host.poll();
        assert!(
            msgs.iter().all(|m| !matches!(m, Msg::DeviceDone(_))),
            "the first login's result reached the second: {msgs:?}"
        );
        assert!(
            host.login.is_some(),
            "the second login can still be cancelled"
        );
        host.cancel_login();
        // Let the cancelled worker finish before the directory goes.
        std::thread::sleep(std::time::Duration::from_millis(1000));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "native")]
    fn signing_in_an_account_that_is_not_active_does_not_reload_the_active_ones_header() {
        // WHY: an agent's own account signed in while default stayed active,
        // and the header still went back to "loading" for default.
        let base = gateway(&[("sk-ar-v1-main", 5.0, 0)]);
        let (dir, env) = home(
            "signed-in-other",
            &format!(
                "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-main\n    base_url: {base}\n  work:\n    base_url: {base}\n"
            ),
        );
        let parsed = ParsedArgs::default();
        let mut host = host_at(&parsed, &env, dir.join("config.yaml"));
        let id = host.login_id;
        host.inbox
            .lock()
            .unwrap()
            .push((id, Msg::DeviceDone(Ok("work".into()))));
        host.login = Some(Arc::new(AtomicBool::new(false)));
        let msgs = host.poll();
        assert!(
            msgs.iter().any(|m| matches!(m, Msg::Reloaded(_))),
            "{msgs:?}"
        );
        assert!(
            msgs.iter()
                .all(|m| !matches!(m, Msg::Identity(Remote::Loading))),
            "{msgs:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[cfg(feature = "native")]
    fn logging_out_the_active_account_hands_over_to_one_that_still_has_a_key() {
        // WHY: after a log out the active account had no key although another
        // account had, so the launcher read "not signed in" and offered nothing
        // but a new sign-in.
        let base = gateway(&[("sk-ar-v1-work", 5.0, 0)]);
        let (dir, env) = home(
            "logout",
            &format!(
                "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-main\n    base_url: {base}\n  work:\n    api_key: sk-ar-v1-work\n    base_url: {base}\n"
            ),
        );
        let parsed = ParsedArgs::default();
        let mut host = host_at(&parsed, &env, dir.join("config.yaml"));
        let msgs = host.logout("default").unwrap();
        assert!(
            msgs.contains(&Msg::Notice(
                "Logged out of \"default\". Now using \"work\".".into()
            )),
            "{msgs:?}"
        );
        let cfg = host.config().unwrap();
        assert_eq!(cfg.active_profile, "work");
        assert!(cfg.profiles["default"].api_key.is_none());
        assert!(host.gather().signed_in);
        assert_eq!(
            host.equivalent.last().map(String::as_str),
            Some("anyr logout && anyr account use work")
        );
        // Another account's log out leaves the active one alone and says so.
        let msgs = host.logout("default").unwrap();
        assert_eq!(
            msgs,
            vec![Msg::Notice("\"default\" has no key to remove.".into())]
        );
    }

    #[test]
    #[cfg(feature = "native")]
    fn removing_a_keyless_account_unbinds_its_agents_and_never_leaves_the_active_one_behind() {
        let (dir, env) = home(
            "remove",
            "active_profile: ghost\nprofiles:\n  ghost:\n    base_url: http://127.0.0.1:9/api\n  work:\n    api_key: sk-ar-v1-work\n    base_url: http://127.0.0.1:9/api\nagents:\n  claude:\n    profile: ghost\n",
        );
        let parsed = ParsedArgs::default();
        let mut host = host_at(&parsed, &env, dir.join("config.yaml"));
        let msgs = host.remove_account("ghost").unwrap();
        assert!(
            msgs.iter().any(|m| matches!(m, Msg::Notice(n) if n.contains("Removed \"ghost\"") && n.contains("claude"))),
            "{msgs:?}"
        );
        let cfg = host.config().unwrap();
        assert_eq!(cfg.active_profile, "work", "the key holder took over");
        assert!(!cfg.profiles.contains_key("ghost"));
        assert!(cfg.agent_binding("claude").is_none(), "claude is unbound");
        let err = host.remove_account("work").unwrap_err();
        assert!(err.contains("only account"), "{err}");
    }

    #[test]
    fn the_exit_recap_lists_every_real_change_and_no_save_that_changed_nothing() {
        // WHY: an empty field saved over an empty field printed an unset
        // command, and only the last change was kept.
        let (dir, env) = home(
            "recap",
            "active_profile: default\nprofiles:\n  default:\n    api_key: sk-ar-v1-main\n",
        );
        let parsed = ParsedArgs::default();
        let mut host = host_at(&parsed, &env, dir.join("config.yaml"));
        host.set(&Setting::UpdateChannel, None).unwrap();
        assert!(host.equivalent.is_empty(), "{:?}", host.equivalent);
        host.set(&Setting::UpdateChannel, Some("beta")).unwrap();
        host.set(&Setting::UpdateChannel, Some("beta")).unwrap();
        host.set(&Setting::UpdateAuto, Some("false")).unwrap();
        assert_eq!(
            host.equivalent,
            [
                "anyr config set update.channel beta",
                "anyr config set update.auto false"
            ]
        );
    }

    #[test]
    fn an_agent_is_ready_by_the_key_it_launches_with_not_the_active_accounts() {
        let cfg_text = "active_profile: main\nprofiles:\n  main:\n    api_key: sk-ar-v1-main\n  work:\n    base_url: http://127.0.0.1:9/api\nagents:\n  claude:\n    profile: work\n";
        let (dir, env) = home("ready", cfg_text);
        let parsed = ParsedArgs::default();
        let host = host_at(&parsed, &env, dir.join("config.yaml"));
        let facts = host.gather();
        let ready = |id: &str| facts.rows.iter().find(|r| r.agent.id == id).unwrap().ready;
        assert!(facts.signed_in);
        assert!(!ready("claude"), "bound to work, which has no key");
        assert!(ready("opencode"), "unbound, so the active account's key");
        // A key in the environment launches everything.
        let mut with_env = env.clone();
        with_env.insert("ANYROUTER_API_KEY".into(), "sk-ar-v1-env".into());
        let facts = host_at(&parsed, &with_env, dir.join("config.yaml")).gather();
        assert!(facts.rows.iter().all(|r| r.ready));
    }

    #[test]
    fn only_accounts_with_a_key_are_offered_as_an_agents_account() {
        let cfg = crate::config::parse_config(
            "active_profile: main\nprofiles:\n  main:\n    api_key: sk-ar-v1-main\n  empty:\n    base_url: http://x/api\n  blank:\n    api_key: \"\"\n",
        );
        assert_eq!(keyed_accounts(&cfg), vec![&"main".to_string()]);
    }

    #[test]
    fn a_rejected_key_notice_names_the_key_to_press() {
        let why = crate::exit::classify(&crate::http::key_rejected_error()).1;
        assert_eq!(
            account_notice(&why, "https://anyrouter.dev/api"),
            "Key rejected, press l to sign in again."
        );
    }

    /// A host with a staged `999.0.0` beside `dir/anyr`, as the background
    /// updater leaves it. The staged file is a script that starts.
    #[cfg(unix)]
    fn staged_host<'a>(
        parsed: &'a ParsedArgs,
        env: &'a BTreeMap<String, String>,
        dir: &Path,
    ) -> LauncherHost<'a> {
        use std::os::unix::fs::PermissionsExt;
        let dest = dir.join("anyr");
        std::fs::write(&dest, "#!/bin/sh\necho old\n").unwrap();
        let pending = crate::autoupdate::sibling(&dest, "pending");
        std::fs::write(&pending, "#!/bin/sh\nexit 0\n").unwrap();
        for p in [&dest, &pending] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let state = crate::autoupdate::UpdateState {
            pending_path: Some(pending.display().to_string()),
            pending_version: Some("999.0.0".into()),
            pending_sha256: Some(crate::upgrade::sha256_hex_file(&pending).unwrap()),
            channel: Some(crate::upgrade::configured_channel(env).as_str().into()),
            ..Default::default()
        };
        state.save(env);
        let mut host = host_at(parsed, env, dir.join("config.yaml"));
        host.update_dest = Some(dest);
        host
    }

    #[cfg(unix)]
    #[test]
    fn a_staged_build_is_reported_once_and_withdrawn_once_it_is_gone() {
        // WHY: the launcher repaints on a message, so the same news twice
        // would repaint an idle screen every few seconds.
        let (dir, env) = home("staged", "");
        let parsed = ParsedArgs::default();
        let mut host = staged_host(&parsed, &env, &dir);
        let ready = Msg::Update(Update::Ready {
            version: "999.0.0".into(),
        });
        assert_eq!(host.update_report(), Some(ready));
        host.update_read = 0;
        assert_eq!(host.update_report(), None, "already told");
        std::fs::remove_file(crate::autoupdate::sibling(&dir.join("anyr"), "pending")).unwrap();
        assert_eq!(host.update_report(), None, "looked a moment ago");
        host.update_read = 0;
        assert_eq!(host.update_report(), Some(Msg::Update(Update::Idle)));
    }

    #[cfg(unix)]
    #[test]
    fn a_launcher_with_the_updater_off_never_looks_for_a_staged_build() {
        // WHY: `ANYR_NO_UPDATE`, CI and `update.auto: false` leave
        // `update_dest` empty, and a build staged by another anyr is then not
        // offered either.
        let (dir, env) = home("off", "");
        let parsed = ParsedArgs::default();
        let mut host = staged_host(&parsed, &env, &dir);
        host.update_dest = None;
        assert_eq!(host.update_report(), None);
        assert_eq!(host.staged_version(), None);
        let flow = host.restart_with(Screen::Home, Vec::new(), |_| panic!("must not start"));
        match flow {
            Ok(Flow::Continue(msgs)) => assert!(
                matches!(msgs.as_slice(), [Msg::Update(Update::Failed { .. })]),
                "{msgs:?}"
            ),
            _ => panic!("expected a failure"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn restart_swaps_in_the_staged_build_and_starts_it_on_the_same_screen() {
        let (dir, env) = home("restart", "");
        let parsed = ParsedArgs::default();
        let mut host = staged_host(&parsed, &env, &dir);
        let dest = dir.join("anyr");
        let mut started = None;
        let args = vec!["--tool".into(), "claude".into()];
        let flow = host.restart_with(
            Screen::Agent(crate::agents::agent("claude").unwrap()),
            args,
            |cmd| {
                started = Some(cmd);
                Ok(7)
            },
        );
        assert!(matches!(flow, Ok(Flow::Exit(7))));
        let cmd = started.expect("the new build was started");
        assert_eq!(cmd.get_program(), dest.as_os_str(), "the installed path");
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["--tool", "claude"]);
        let screen = cmd.get_envs().find(|(k, _)| *k == "ANYR_TUI_SCREEN");
        assert_eq!(
            screen.and_then(|(_, v)| v),
            Some(std::ffi::OsStr::new("agent:claude"))
        );
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "#!/bin/sh\nexit 0\n"
        );
        let prev = crate::autoupdate::sibling(&dest, "prev");
        assert_eq!(
            std::fs::read_to_string(prev).unwrap(),
            "#!/bin/sh\necho old\n"
        );
        assert_eq!(host.staged, None);
    }

    #[cfg(unix)]
    #[test]
    fn a_staged_build_that_changed_on_disk_is_refused_and_the_old_one_keeps_running() {
        // WHY: the staged file sits in a user-writable dir; a restart must
        // never run bytes that were not verified, and must say why not.
        let (dir, env) = home("tamper", "");
        let parsed = ParsedArgs::default();
        let mut host = staged_host(&parsed, &env, &dir);
        let dest = dir.join("anyr");
        std::fs::write(crate::autoupdate::sibling(&dest, "pending"), "evil").unwrap();
        let flow = host.restart_with(Screen::Home, Vec::new(), |_| panic!("must not start"));
        let Ok(Flow::Continue(msgs)) = flow else {
            panic!("expected the launcher to carry on");
        };
        match msgs.as_slice() {
            [Msg::Update(Update::Failed { reason })] => {
                assert!(
                    reason.contains("changed on disk since it was verified"),
                    "{reason}"
                )
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            std::fs::read_to_string(&dest).unwrap(),
            "#!/bin/sh\necho old\n"
        );
        assert!(!crate::autoupdate::sibling(&dest, "prev").exists());
    }
}
