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
use crate::cmd::login::save_login;
use crate::cmd::models::{models_for_picker, pick_list, pick_model, save_model_slot};
use crate::cmd::settings::{self, Setting};
use crate::config::{load_config, set_active_profile, write_config, Config, ConfigError};
use crate::install::{agent_available, ensure_tool_installed, resolve_executable, Install};
use crate::key::{mask_api_key, no_key_error, resolve_api_key, resolve_base_url};
use crate::launcher::view::{listing, view};
use crate::launcher::{Device, Effect, Facts, Flow, Host, Launcher, Msg, Remote, Screen, Seen};
use crate::parse::{get_string_flag, ParsedArgs};
use crate::term::{self, Caps};

pub(crate) fn run_menu(parsed: &ParsedArgs, env: &BTreeMap<String, String>) -> Result<i32, String> {
    let screen = env
        .get("ANYR_TUI_SCREEN")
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
        equivalent: None,
        inbox: Arc::new(Mutex::new(Vec::new())),
        login: None,
        tick: 0,
        told: None,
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
    // swaps, so a running agent is undisturbed.
    #[cfg(feature = "native")]
    let _check_ticker = crate::autoupdate::spawn_periodic_check(env.clone());
    host.warm();
    let mut m = Launcher::new(facts, screen);
    let (cols, rows) = window_size(env);
    let caps = Caps::detect(env, true, cols, rows);
    let code = match caps.driver {
        #[cfg(feature = "native")]
        term::Driver::Fullscreen => crate::launcher::live::run(&mut m, &mut host, env)?,
        _ => crate::launcher::line::run(
            &mut m,
            &mut host,
            caps,
            cols,
            &mut std::io::stdin().lock(),
            &mut std::io::stdout(),
        )?,
    };
    if let Some(line) = &host.equivalent {
        eprintln!("{}", term::dim(line));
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
    /// The command for the last change, printed on the way out.
    equivalent: Option<String>,
    /// What the login worker reports, picked up by `poll`.
    inbox: Arc<Mutex<Vec<Msg>>>,
    /// The cancel flag of the login in progress.
    login: Option<Arc<AtomicBool>>,
    /// The second the last `Tick` named.
    tick: u64,
    /// The failure the last notice told, so a repeat is not told again.
    told: Option<String>,
}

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

/// What the model picker is titled: the agent it picks for, in the launcher's
/// own words, not the config key.
fn model_title(setting: Option<&Setting>) -> String {
    let agent = |id: &str| crate::agents::agent(id).map_or(id, |a| a.name).to_string();
    match setting {
        Some(Setting::Model(id)) => format!("Model for {}", agent(id)),
        Some(tier @ Setting::ClaudeTier(_)) => {
            let key = tier.key();
            let name = key.rsplit('.').next().unwrap_or_default();
            let mut chars = name.chars();
            let name: String = chars
                .next()
                .map(|c| c.to_uppercase().chain(chars).collect())
                .unwrap_or_default();
            format!("{name} model for {}", agent("claude"))
        }
        _ => "Default model".into(),
    }
}

fn quoted(value: &str) -> String {
    if value.contains(char::is_whitespace) {
        format!("'{value}'")
    } else {
        value.to_string()
    }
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

    fn key_and_base(&self, cfg: &Config) -> (Option<String>, String) {
        let profile = cfg.profiles.get(&cfg.active_profile);
        (
            resolve_api_key(&self.parsed.flags, self.env, profile),
            resolve_base_url(&self.parsed.flags, profile),
        )
    }

    fn gather(&self) -> Facts {
        let (cfg, broken) = match self.config() {
            Ok(cfg) => (cfg, None),
            Err(e) => (
                Config::default(),
                Some(format!("{}: {}", tilde(&self.path, self.env), e.detail)),
            ),
        };
        let (key, base_url) = self.key_and_base(&cfg);
        let seen = Seen {
            key,
            base_url,
            config_error: broken,
            identities: crate::identity::Store::read(&self.path),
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
            let (key, base) = self.key_and_base(&cfg);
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
            let (key, base) = self.key_and_base(&cfg);
            let Ok(mut cache) = self.cache.lock() else {
                return;
            };
            if forget {
                *cache = CreditsCache::fresh();
                self.told = None;
            }
            self.seen = cache.gen;
            drop(cache);
            let remember = (self.path.clone(), cfg.active_profile.clone());
            crate::cmd::dispatch::kick_credits_refresh(&self.cache, base, key, remember);
        }
        #[cfg(not(feature = "native"))]
        let _ = forget;
    }

    fn set(&mut self, setting: &Setting, value: Option<&str>) -> Result<Vec<Msg>, String> {
        let mut cfg = self.config()?;
        settings::set(&mut cfg, &setting.key(), setting, value)?;
        write_config(&cfg, &self.path)?;
        let bin = self.bin();
        self.equivalent = Some(match value {
            Some(v) => format!("{bin} config set {} {}", setting.key(), quoted(v)),
            None => format!("{bin} config unset {}", setting.key()),
        });
        Ok(Vec::new())
    }

    fn pick_model(&mut self, setting: Option<Setting>) -> Result<Vec<Msg>, String> {
        let cfg = self.config()?;
        let (key, base) = self.key_and_base(&cfg);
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
                save_model_slot(Some(cfg), &self.path, "default", &id)?;
                self.equivalent = Some(format!("{} models use {id}", self.bin()));
                Ok(Vec::new())
            }
        }
    }

    fn pick_account(&mut self, agent: &Agent) -> Result<Vec<Msg>, String> {
        let cfg = self.config()?;
        let names: Vec<&String> = cfg.profiles.keys().collect();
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
        self.equivalent = Some(format!("{} agents install {}", self.bin(), agent.id));
        Ok(vec![Msg::Notice(format!(
            "Installed {} at {resolved}",
            agent.id
        ))])
    }

    fn switch_account(&mut self, name: &str) -> Result<Vec<Msg>, String> {
        let cfg = set_active_profile(self.config()?, name)?;
        write_config(&cfg, &self.path)?;
        self.equivalent = Some(format!("{} account use {name}", self.bin()));
        self.kick();
        Ok(vec![
            Msg::Identity(Remote::Loading),
            Msg::Credits(Remote::Loading),
        ])
    }

    fn edit_config(&mut self) -> Result<Vec<Msg>, String> {
        #[cfg(feature = "native")]
        {
            use crate::cmd::config_file::{edit_file, Os};
            let before = std::fs::read(&self.path).ok();
            edit_file(&self.path, self.env, Os::current())?;
            self.equivalent = Some(format!("{} config edit", self.bin()));
            let shown = tilde(&self.path, self.env);
            // WHY: quitting the editor without a change saved nothing.
            Ok(vec![Msg::Notice(
                if before == std::fs::read(&self.path).ok() {
                    format!("No changes to {shown}")
                } else {
                    format!("Saved {shown}")
                },
            )])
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
        let base = self.key_and_base(&cfg).1;
        let browser = crate::auth::browser_likely_available(self.env);
        self.login_worker(LoginJob::Device { base, browser }, account, agent);
        Ok(Vec::new())
    }

    fn cancel_login(&mut self) {
        if let Some(cancel) = self.login.take() {
            cancel.store(true, Ordering::SeqCst);
        }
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
        let cancel = Arc::new(AtomicBool::new(false));
        self.login = Some(cancel.clone());
        let (inbox, parsed, env) = (self.inbox.clone(), self.parsed.clone(), self.env.clone());
        std::thread::spawn(move || {
            let send = |msg: Msg| {
                if !cancel.load(Ordering::SeqCst) {
                    if let Ok(mut queue) = inbox.lock() {
                        queue.push(msg);
                    }
                }
            };
            let key = match job {
                LoginJob::Paste(key) => Ok(key),
                LoginJob::Device { base, browser } => crate::auth::start_device_flow(&base, None)
                    .and_then(|start| {
                        let opened = browser && crate::auth::open_url(&start.verification_uri);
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
                    save_login(&parsed, &env, &key, account.as_deref(), agent.map(|a| a.id))
                })
                .map(|saved| saved.account);
            send(Msg::DeviceDone(done));
        });
    }

    fn open(&mut self, target: &str, what: &str) -> Vec<Msg> {
        let note = if crate::auth::open_url(target) {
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
                self.equivalent = Some(format!("{} {}", self.bin(), agent.id));
                return Ok(Flow::Exit(code));
            }
            Effect::Install(agent) => self.install(agent),
            Effect::PickModel(setting) => self.pick_model(setting),
            Effect::PickAccount(agent) => self.pick_account(agent),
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
            Effect::Logout(name) => {
                let active = self.config().map_err(|e| e.to_string())?.active_profile;
                crate::cmd::account::clear_keys(&self.path, Some(name.clone())).map(|_| {
                    // WHY: a bare `logout` removes the active account's key, so
                    // the printed command must name any other account.
                    let bin = self.bin();
                    self.equivalent = Some(if name == active {
                        format!("{bin} logout")
                    } else {
                        format!("{bin} logout --profile {name}")
                    });
                    Vec::new()
                })
            }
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
        };
        let mut msgs = vec![Msg::Reloaded(self.gather())];
        match done {
            Ok(more) => msgs.extend(more),
            Err(err) if err == "Cancelled." => {}
            Err(err) => msgs.push(Msg::Notice(crate::exit::classify(&err).1)),
        }
        Ok(Flow::Continue(msgs))
    }

    fn poll(&mut self) -> Vec<Msg> {
        let mut msgs = Vec::new();
        let now = unix_now();
        if now != self.tick {
            self.tick = now;
            msgs.push(Msg::Tick(now));
        }
        let reports: Vec<Msg> = self
            .inbox
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();
        for msg in reports {
            let signed_in = matches!(msg, Msg::DeviceDone(Ok(_)));
            if matches!(msg, Msg::DeviceDone(_)) {
                self.login = None;
            }
            msgs.push(msg);
            if signed_in {
                self.equivalent = Some(format!("{} login", self.bin()));
                self.kick();
                msgs.extend([
                    Msg::Reloaded(self.gather()),
                    Msg::Identity(Remote::Loading),
                    Msg::Credits(Remote::Loading),
                ]);
            }
        }
        msgs.extend(self.credits_report());
        msgs
    }
}

/// The notice for an account lookup that failed. `why` may still carry an
/// exit-code tag; it is stripped here, where it becomes text for the screen.
fn account_notice(why: &str, base: &str) -> String {
    use crate::http::{BUSY, UNREACHABLE};
    let why = crate::exit::classify(why).1;
    let host = crate::cmd::models::gateway_host(base);
    if why.starts_with(BUSY) {
        format!("{why} Press r to retry.")
    } else if why.to_ascii_lowercase().contains("timed out") {
        let secs = crate::cmd::dispatch::LOOKUP_DEADLINE.as_secs();
        format!("Timed out after {secs}s reaching {host}. Press r to retry.")
    } else if why.starts_with(UNREACHABLE) {
        format!("Could not reach {host}. Check your connection, then press r to retry.")
    } else {
        format!("Could not load your account from {base}: {why}")
    }
}

impl LauncherHost<'_> {
    fn credits_report(&mut self) -> Vec<Msg> {
        let Ok(cache) = self.cache.lock() else {
            return Vec::new();
        };
        if cache.gen <= self.seen {
            return Vec::new();
        }
        self.seen = cache.gen;
        let (identity, credits) = (cache.me.remote(), cache.value.remote());
        let learned = cache.me.fresh().is_some();
        // An older gateway without /v1/me still answers credits; that is not
        // worth a notice. No credits is.
        let why = cache.value.failure().map(str::to_string);
        drop(cache);
        let mut msgs = vec![Msg::Identity(identity), Msg::Credits(credits)];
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
                if let Ok(cfg) = self.config() {
                    let base = self.key_and_base(&cfg).1;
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

    #[test]
    fn a_failed_lookup_reads_as_a_sentence_with_no_exit_code_in_front() {
        let base = "https://anyrouter.dev/api";
        // WHY: the credits lookup returns its error tagged with an exit code;
        // the tag showed up on screen as a stray "1" before the message.
        let busy = crate::exit::tag(1, "AnyRouter is busy right now (HTTP 503).");
        let scope = crate::http::scope_error("credits");
        for (why, want) in [
            (
                busy,
                "AnyRouter is busy right now (HTTP 503). Press r to retry.".to_string(),
            ),
            (
                "Could not reach AnyRouter: https://anyrouter.dev/api/v1/me: could not connect"
                    .to_string(),
                "Could not reach anyrouter.dev. Check your connection, then press r to retry."
                    .to_string(),
            ),
            (
                "Could not reach AnyRouter: https://anyrouter.dev/api/v1/me: timed out".to_string(),
                "Timed out after 8s reaching anyrouter.dev. Press r to retry.".to_string(),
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
        let dir = std::env::temp_dir().join(format!("anyr-menu-broken-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.yaml");
        std::fs::write(&path, "profiles: [\n").unwrap();
        let (parsed, env) = (ParsedArgs::default(), BTreeMap::new());
        let mut host = LauncherHost {
            parsed: &parsed,
            env: &env,
            path: path.clone(),
            cache: Arc::new(Mutex::new(CreditsCache::fresh())),
            seen: 0,
            equivalent: None,
            inbox: Arc::new(Mutex::new(Vec::new())),
            login: None,
            tick: 0,
            told: None,
        };
        let msgs = host.start_login(None, None).unwrap();
        assert!(host.login.is_none(), "no worker was started");
        match msgs.as_slice() {
            [Msg::DeviceDone(Err(why))] => assert!(why.contains("line 1"), "{why}"),
            other => panic!("{other:?}"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
