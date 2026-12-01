//! `anyr menu` and bare `anyr`: gather the facts, pick a driver, and run the
//! effects the launcher asks for. Every write goes through `settings::set`, the
//! same code as `anyr config set`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::agents::Agent;
use crate::cmd::dispatch::{
    catalog_lookup_enabled, config_path, persist_tool_command, tool_command_for, tui_wants_dump,
    CreditsCache,
};
use crate::cmd::launch::run_launch;
use crate::cmd::login::run_login;
use crate::cmd::models::{models_for_picker, pick_list, pick_model, save_model_slot};
use crate::cmd::settings::{self, Setting};
use crate::config::{set_active_profile, write_config, Config};
use crate::install::{agent_available, ensure_tool_installed, resolve_executable, Install};
use crate::key::{
    load_config_if_present, mask_api_key, no_key_error, resolve_api_key, resolve_base_url,
};
use crate::launcher::view::{listing, view};
use crate::launcher::{Effect, Facts, Flow, Host, Launcher, Msg, Remote, Screen, Seen};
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
}

/// `~/…` for a path under the home directory.
fn tilde(path: &Path, env: &BTreeMap<String, String>) -> String {
    let shown = path.display().to_string();
    match env.get("HOME").filter(|h| !h.is_empty()) {
        Some(home) if shown.starts_with(home.as_str()) => format!("~{}", &shown[home.len()..]),
        _ => shown,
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
    fn config(&self) -> Config {
        load_config_if_present(&self.path).unwrap_or_default()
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
        let cfg = self.config();
        let (key, base_url) = self.key_and_base(&cfg);
        let seen = Seen {
            key,
            base_url,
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
            let cfg = self.config();
            let (key, base) = self.key_and_base(&cfg);
            crate::cmd::models::warm_picker_catalog(self.path.parent(), base, key, self.env);
            self.kick();
        }
    }

    fn kick(&mut self) {
        #[cfg(feature = "native")]
        {
            let cfg = self.config();
            let (key, base) = self.key_and_base(&cfg);
            if let Ok(mut cache) = self.cache.lock() {
                *cache = CreditsCache::fresh();
            }
            self.seen = 0;
            crate::cmd::dispatch::kick_credits_refresh(&self.cache, base, key);
        }
    }

    fn set(&mut self, setting: &Setting, value: Option<&str>) -> Result<Vec<Msg>, String> {
        let mut cfg = self.config();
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
        let cfg = self.config();
        let (key, base) = self.key_and_base(&cfg);
        let models = models_for_picker(self.path.parent(), &base, key.as_deref(), self.env);
        if models.models.is_empty() && catalog_lookup_enabled(self.env) {
            return Err(
                "Could not load the model catalog. Check your connection and try again.".into(),
            );
        }
        let shared = cfg
            .profiles
            .get(&cfg.active_profile)
            .map(|p| p.default_model().to_string());
        let current = setting
            .as_ref()
            .and_then(|s| settings::get(&cfg, s))
            .or(shared);
        let title = setting
            .as_ref()
            .map_or("default model".to_string(), Setting::key);
        let id = pick_model(&models, current.as_deref(), &title)?;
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
        let cfg = self.config();
        let names: Vec<&String> = cfg.profiles.keys().collect();
        if names.is_empty() {
            return Err(no_key_error());
        }
        let current = settings::get(&cfg, &Setting::Account(agent.id.into()))
            .unwrap_or_else(|| cfg.active_profile.clone());
        let labels: Vec<String> = names
            .iter()
            .map(|n| {
                let key = mask_api_key(cfg.profiles[*n].api_key.as_deref());
                format!("{n}  ·  {key}")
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
        let cfg = set_active_profile(self.config(), name)?;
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
            edit_file(&self.path, self.env, Os::current())?;
            self.equivalent = Some(format!("{} config edit", self.bin()));
            Ok(vec![Msg::Notice(format!(
                "Saved {}",
                tilde(&self.path, self.env)
            ))])
        }
        #[cfg(not(feature = "native"))]
        Err(format!("Edit {} in your editor.", self.path.display()))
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
            Effect::StartLogin => run_login(self.parsed, self.env).map(|_| Vec::new()),
            Effect::Refresh => {
                self.kick();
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
            Err(err) => msgs.push(Msg::Notice(err)),
        }
        Ok(Flow::Continue(msgs))
    }

    fn poll(&mut self) -> Vec<Msg> {
        let Ok(cache) = self.cache.lock() else {
            return Vec::new();
        };
        if cache.gen <= self.seen {
            return Vec::new();
        }
        self.seen = cache.gen;
        let identity = match &cache.me {
            Some(Ok(me)) => Remote::Ready(me.clone()),
            _ => Remote::Failed("account lookup failed".into()),
        };
        let credits = match &cache.value {
            Some(Ok(s)) => Remote::Ready(s.clone()),
            _ => Remote::Failed("credits lookup failed".into()),
        };
        vec![Msg::Identity(identity), Msg::Credits(credits)]
    }
}
