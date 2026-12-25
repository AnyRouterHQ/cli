//! The launcher: one model for every screen. `update` turns a key or a
//! report from the host into the next state and at most one `Effect`, and
//! `view` draws a state; neither does I/O, so both build on every target.
//! `live` (native) and `line` draw it, and `cmd::menu` runs the effects.

pub mod line;
#[cfg(feature = "native")]
pub mod live;
pub mod view;

#[cfg(test)]
mod frames;

use std::collections::VecDeque;

use crate::agents::{Agent, AGENTS};
use crate::cmd::settings::{self, Setting, Tier};
use crate::config::Config;
use crate::http::MeInfo;
use crate::identity::Identity;
use crate::team::{self, Role, Team};

#[cfg_attr(not(feature = "native"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Esc,
    Backspace,
    Char(char),
    Ctrl(char),
}

/// The environment variable that names the screen the launcher opens on. It
/// belongs to the launcher: an agent it starts never gets it.
#[cfg_attr(not(feature = "native"), allow(dead_code))]
pub const SCREEN_ENV: &str = "ANYR_TUI_SCREEN";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Screen {
    Home,
    Agent(&'static Agent),
    Account,
    Settings,
    Login,
}

/// What the launcher knows about a newer build. The check and the download
/// run in the background updater (`autoupdate`), a detached process that
/// shows no progress, so the launcher only learns how it ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Update {
    #[default]
    Idle,
    /// A verified build is staged beside the binary; `U` swaps it in and
    /// restarts into it.
    Ready { version: String },
    /// The staged build could not be installed. The running version stays.
    Failed { reason: String },
}

#[derive(Debug, Clone, PartialEq)]
pub enum Login {
    Starting,
    Waiting(Device),
    Failed(String),
}

/// A device login the gateway started: what to open and what to check.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    /// The page, with the code already in it.
    pub uri: String,
    pub code: String,
    /// A browser was opened on this machine.
    pub opened: bool,
    /// Unix seconds.
    pub expires_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenKind {
    Any,
    Home,
    Agent,
    Account,
    Settings,
    Login,
}

impl Screen {
    pub fn kind(&self) -> ScreenKind {
        match self {
            Screen::Home => ScreenKind::Home,
            Screen::Agent(_) => ScreenKind::Agent,
            Screen::Account => ScreenKind::Account,
            Screen::Settings => ScreenKind::Settings,
            Screen::Login => ScreenKind::Login,
        }
    }

    /// The `ANYR_TUI_SCREEN` name that reopens this screen. A login in
    /// progress dies with the process, so it reopens on Home.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    pub fn name(&self) -> String {
        match self {
            Screen::Home | Screen::Login => "home".into(),
            Screen::Agent(agent) => format!("agent:{}", agent.id),
            Screen::Account => "account".into(),
            Screen::Settings => "settings".into(),
        }
    }

    /// `ANYR_TUI_SCREEN`: `home`, `agent:<id>`, `account` or `settings`.
    pub fn named(name: &str) -> Option<Screen> {
        match name.trim() {
            "home" => Some(Screen::Home),
            "account" => Some(Screen::Account),
            "settings" => Some(Screen::Settings),
            "login" => Some(Screen::Login),
            other => other
                .strip_prefix("agent:")
                .and_then(crate::agents::agent)
                .map(Screen::Agent),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Modal {
    /// The key list; `at` is the line the overlay is scrolled to.
    Help {
        at: usize,
    },
    /// A list to choose one value from; `at` is the line under the cursor.
    Pick {
        options: Vec<Option<String>>,
        at: usize,
    },
    Confirm {
        question: String,
        yes: Effect,
    },
    Input {
        field: InputField,
        text: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputField {
    Args(&'static Agent),
    /// A pasted API key, never drawn.
    Key,
    AccountName,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Remote<T> {
    Loading,
    Ready(T),
    /// The last good value, and why the refresh after it failed.
    Stale(T, String),
    Failed(String),
}

impl<T> Remote<T> {
    /// The value, fresh or stale.
    pub fn value(&self) -> Option<&T> {
        match self {
            Remote::Ready(v) | Remote::Stale(v, _) => Some(v),
            Remote::Loading | Remote::Failed(_) => None,
        }
    }
}

/// A value an agent either sets itself or takes from the shared default.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Inherited(String),
    Own(String),
}

impl Value {
    pub fn text(&self) -> &str {
        match self {
            Value::Inherited(s) | Value::Own(s) => s,
        }
    }

    pub fn is_own(&self) -> bool {
        matches!(self, Value::Own(_))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AccountRow {
    pub name: String,
    pub key_masked: String,
    /// Whether the account holds a key, so there is something to log out of.
    pub has_key: bool,
    /// Who the gateway last said this account is, from the identity cache.
    pub identity: Option<Identity>,
}

/// What a key column says for an account that holds none.
pub const NO_KEY: &str = "no key";

impl AccountRow {
    /// The row as the pickers and lists print it: who, key name, masked key.
    pub fn label(&self) -> String {
        crate::identity::label(
            &self.name,
            self.identity.as_ref(),
            if self.has_key {
                &self.key_masked
            } else {
                NO_KEY
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentRow {
    pub agent: &'static Agent,
    /// Where the binary is; None when the agent is not installed.
    pub path: Option<String>,
    pub model: Value,
    pub account: Value,
    /// Whether a launch of this agent finds a key: its own, the one in the
    /// environment, or the one of the account it launches with. The active
    /// account's key says nothing about an agent bound to another account.
    pub ready: bool,
    pub args: Value,
    pub yolo: Value,
    pub exacto: bool,
    pub tools: bool,
    pub context_1m: bool,
    /// The saved reasoning effort (`agents.<id>.effort`); None when unset.
    pub effort: Option<String>,
    /// The model of each team role, None while it follows the main one. Empty
    /// for an agent that runs no team.
    pub team: Vec<(Role, Option<Value>)>,
    /// Claude only: the model each tier maps to.
    pub tiers: Vec<(Tier, Value)>,
}

/// Everything the screens show that comes from the config file and the
/// machine. Replaced whole after every save.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    pub version: String,
    /// How the user ran anyr, for the command lines the screens print.
    pub bin: String,
    pub config_path: String,
    pub signed_in: bool,
    pub active: String,
    pub key_masked: String,
    pub base_url: String,
    pub accounts: Vec<AccountRow>,
    pub default_model: String,
    pub default_agent: Option<String>,
    pub last_agent: Option<String>,
    /// Installed first, the preferred agent first of all.
    pub rows: Vec<AgentRow>,
    pub auto_update: Option<bool>,
    pub channel: Option<String>,
    pub mcp_auto: Option<bool>,
    /// Home lists the agents that are not installed, not just their count.
    pub show_uninstalled: bool,
    /// Why the config file cannot be used, when it cannot. Nothing is written
    /// until it parses again.
    pub config_error: Option<String>,
    /// The environment variable that turns auto-update off whatever the
    /// config says.
    pub update_off_by: Option<&'static str>,
}

/// What `Facts::gather` needs besides the config file.
pub struct Seen {
    pub key: Option<String>,
    pub base_url: String,
    pub config_path: String,
    pub bin: String,
    /// `--tool`, the pinned agent, or the last one launched.
    pub preferred: Option<String>,
    pub config_error: Option<String>,
    pub update_off_by: Option<&'static str>,
    /// What the identity cache holds, read once.
    pub identities: crate::identity::Store,
    /// The agents whose launch finds a key.
    pub ready: Vec<&'static str>,
}

fn nonempty(v: Option<&str>) -> Option<String> {
    v.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

impl Facts {
    /// Pure: `installed` answers where an agent's binary is.
    pub fn gather(
        cfg: &Config,
        seen: Seen,
        installed: &dyn Fn(&'static Agent) -> Option<String>,
    ) -> Facts {
        let profile = cfg.profiles.get(&cfg.active_profile);
        let default_model = crate::spawn::display_model_id(
            profile.map_or(crate::config::DEFAULT_MODEL, |p| p.default_model()),
        );
        let all: Vec<AgentRow> = AGENTS
            .iter()
            .map(|agent| {
                let mut row = agent_row(cfg, agent, installed(agent), &default_model);
                row.ready = seen.ready.contains(&agent.id);
                row
            })
            .collect();
        let preferred = seen.preferred.as_deref();
        let rank = |r: &AgentRow| match (&r.path, Some(r.agent.id) == preferred) {
            (None, _) => 2,
            (Some(_), true) => 0,
            (Some(_), false) => 1,
        };
        // Three passes keep table order within each group without a sort.
        let mut rows = Vec::with_capacity(all.len());
        for want in 0..3 {
            rows.extend(all.iter().filter(|r| rank(r) == want).cloned());
        }
        Facts {
            version: crate::VERSION.to_string(),
            bin: seen.bin,
            config_path: seen.config_path,
            signed_in: seen.key.is_some(),
            active: cfg.active_profile.clone(),
            key_masked: crate::key::mask_api_key(seen.key.as_deref()),
            base_url: seen.base_url,
            accounts: {
                cfg.profiles
                    .iter()
                    .map(|(name, p)| AccountRow {
                        name: name.clone(),
                        key_masked: crate::key::mask_api_key(p.api_key.as_deref()),
                        has_key: nonempty(p.api_key.as_deref()).is_some(),
                        identity: seen.identities.get(name, p.api_key.as_deref()),
                    })
                    .collect()
            },
            default_model,
            default_agent: settings::get(cfg, &Setting::DefaultAgent),
            last_agent: cfg.last_tool.clone(),
            rows,
            auto_update: cfg.auto_update,
            channel: cfg.channel.clone(),
            mcp_auto: cfg.mcp_auto,
            show_uninstalled: cfg.show_uninstalled.unwrap_or(false),
            config_error: seen.config_error,
            update_off_by: seen.update_off_by,
        }
    }

    pub fn row(&self, agent: &Agent) -> Option<&AgentRow> {
        self.rows.iter().find(|r| r.agent == agent)
    }

    /// Home, top to bottom: the installed agents, the row that shows or hides
    /// the missing ones, those when shown, then the shortcuts. With nothing
    /// installed every agent shows, so a new user sees what there is.
    pub fn home_rows(&self) -> Vec<HomeRow> {
        let (installed, missing): (Vec<&AgentRow>, Vec<&AgentRow>) =
            self.rows.iter().partition(|r| r.path.is_some());
        let mut rows: Vec<HomeRow> = installed.iter().map(|r| HomeRow::Agent(r.agent)).collect();
        let none_installed = rows.is_empty();
        if !none_installed && !missing.is_empty() {
            rows.push(HomeRow::Missing);
        }
        if none_installed || self.show_uninstalled {
            rows.extend(missing.iter().map(|r| HomeRow::Agent(r.agent)));
        }
        rows.extend(SHORTCUTS.map(HomeRow::Shortcut));
        rows
    }

    pub fn missing_count(&self) -> usize {
        self.rows.iter().filter(|r| r.path.is_none()).count()
    }
}

/// A row of Home.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HomeRow {
    Agent(&'static Agent),
    /// Shows or hides the agents that are not installed.
    Missing,
    Shortcut(Shortcut),
}

/// The rows under the agents that open another screen, so Home does not
/// lean on hotkeys alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shortcut {
    Account,
    Model,
    Config,
}

pub const SHORTCUTS: [Shortcut; 3] = [Shortcut::Account, Shortcut::Model, Shortcut::Config];

fn agent_row(
    cfg: &Config,
    agent: &'static Agent,
    path: Option<String>,
    default_model: &str,
) -> AgentRow {
    let id = agent.id.to_string();
    let binding = cfg.agent_binding(agent.id);
    let own = |v: Option<String>, fallback: &str| match v {
        Some(v) => Value::Own(v),
        None => Value::Inherited(fallback.to_string()),
    };
    let on = |s: Setting| settings::get(cfg, &s).is_some();
    let profile = cfg
        .profiles
        .get(&settings::tier_account(cfg))
        .cloned()
        .unwrap_or_default();
    let tiers = if agent.id == "claude" {
        [Tier::Haiku, Tier::Sonnet, Tier::Opus, Tier::Fable]
            .into_iter()
            .map(|t| {
                let set = settings::get(cfg, &Setting::ClaudeTier(t));
                let fallback = match t {
                    Tier::Haiku => profile.claude_haiku(),
                    Tier::Sonnet => profile.claude_sonnet(),
                    Tier::Opus => profile.claude_opus(),
                    Tier::Fable => profile.claude_fable(),
                };
                (t, own(set, fallback))
            })
            .collect()
    } else {
        Vec::new()
    };
    let roles = Role::ALL.into_iter().filter(|_| team::supports(agent.id));
    let team = roles
        .map(|role| {
            let mine = settings::get(cfg, &Setting::AgentRole(id.clone(), role)).map(Value::Own);
            let shared = || settings::get(cfg, &Setting::TeamRole(role)).map(Value::Inherited);
            (role, mine.or_else(shared))
        })
        .collect();
    AgentRow {
        agent,
        path,
        team,
        model: own(
            nonempty(binding.and_then(|b| b.default_model.as_deref()))
                .map(|m| crate::spawn::display_model_id(&m)),
            default_model,
        ),
        account: own(
            nonempty(binding.and_then(|b| b.profile.as_deref())),
            &cfg.active_profile,
        ),
        ready: false,
        args: own(settings::get(cfg, &Setting::Args(id.clone())), "none"),
        yolo: own(
            settings::get(cfg, &Setting::Yolo(id.clone())).map(|v| on_off(v == "true").into()),
            "off",
        ),
        exacto: on(Setting::Exacto(id.clone())),
        tools: on(Setting::Tools(id.clone())),
        context_1m: on(Setting::Context1m(id.clone())),
        effort: settings::get(cfg, &Setting::Effort(id)),
        tiers,
    }
}

pub fn on_off(on: bool) -> &'static str {
    if on {
        "on"
    } else {
        "off"
    }
}

/// A row of the agent screen.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Field {
    Model,
    Role(Role),
    Account,
    Args,
    Yolo,
    Exacto,
    Tools,
    Context1m,
    Tier(Tier),
    Install,
}

impl Field {
    pub fn for_agent(agent: &Agent, installed: bool) -> Vec<Field> {
        let mut fields = vec![Field::Model];
        if team::supports(agent.id) {
            fields.extend(Role::ALL.map(Field::Role));
        }
        fields.extend([
            Field::Account,
            Field::Args,
            Field::Yolo,
            Field::Exacto,
            Field::Tools,
            Field::Context1m,
        ]);
        if agent.id == "claude" {
            fields.extend([Tier::Haiku, Tier::Sonnet, Tier::Opus, Tier::Fable].map(Field::Tier));
        }
        if !installed {
            fields.push(Field::Install);
        }
        fields
    }

    /// The setting this row writes; None for the install row.
    pub fn setting(self, agent: &Agent) -> Option<Setting> {
        let id = agent.id.to_string();
        Some(match self {
            Field::Model => Setting::Model(id),
            Field::Role(role) => Setting::AgentRole(id, role),
            Field::Account => Setting::Account(id),
            Field::Args => Setting::Args(id),
            Field::Yolo => Setting::Yolo(id),
            Field::Exacto => Setting::Exacto(id),
            Field::Tools => Setting::Tools(id),
            Field::Context1m => Setting::Context1m(id),
            Field::Tier(t) => Setting::ClaudeTier(t),
            Field::Install => return None,
        })
    }
}

/// A row of the settings screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pref {
    Model,
    Agent,
    AutoUpdate,
    Channel,
    Mcp,
    ConfigFile,
}

pub const PREFS: [Pref; 6] = [
    Pref::Model,
    Pref::Agent,
    Pref::AutoUpdate,
    Pref::Channel,
    Pref::Mcp,
    Pref::ConfigFile,
];

impl Pref {
    pub fn setting(self) -> Option<Setting> {
        match self {
            Pref::Agent => Some(Setting::DefaultAgent),
            Pref::AutoUpdate => Some(Setting::UpdateAuto),
            Pref::Channel => Some(Setting::UpdateChannel),
            Pref::Mcp => Some(Setting::McpAuto),
            Pref::Model | Pref::ConfigFile => None,
        }
    }
}

// `Reloaded` carries every fact, and a message is handled once, so boxing it
// would only add a hop.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    Key(Key),
    Reloaded(Facts),
    Identity(Remote<MeInfo>),
    Credits(Remote<String>),
    /// Spend since midnight UTC, once known.
    Today(Option<String>),
    Notice(String),
    /// Unix seconds, for the login countdown.
    Tick(u64),
    DeviceStarted(Device),
    /// The account a login saved, or why it failed.
    DeviceDone(Result<String, String>),
    /// The gateway's idea of a team for an agent, to review.
    Suggested(&'static Agent, Team),
    /// The updater's outcome, from the host.
    Update(Update),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    None,
    Quit,
    Launch(&'static Agent),
    Install(&'static Agent),
    /// Pick a model and store it in the setting; None is the shared default.
    PickModel(Option<Setting>),
    PickAccount(&'static Agent),
    /// Ask the gateway for a team; the answer comes as `Msg::Suggested`.
    SuggestTeam(&'static Agent),
    /// Save every role of a reviewed team as the agent's own.
    SetTeam(&'static Agent, Team),
    Set(Setting, Option<String>),
    SwitchAccount(String),
    /// Start a device login on a worker; None signs in the active account.
    /// `agent` is the one to launch once signed in.
    StartLogin {
        account: Option<String>,
        agent: Option<&'static Agent>,
    },
    CancelLogin,
    /// A pasted key, for the account the login is for.
    PasteKey {
        key: String,
        account: Option<String>,
        agent: Option<&'static Agent>,
    },
    Logout(String),
    /// Remove an account that holds no key.
    RemoveAccount(String),
    Refresh,
    /// Swap in the staged build and start it on the screen the user is on.
    Restart(Screen),
    EditConfig,
    OpenConfig,
    OpenDashboard,
}

impl Effect {
    /// Effects that draw a picker on the screen the launcher holds: leaving
    /// the alternate screen for them would flash the shell.
    pub fn keeps_screen(&self) -> bool {
        matches!(self, Effect::PickModel(_) | Effect::PickAccount(_))
    }

    /// Effects that print, prompt or hand the terminal to another program.
    pub fn needs_terminal(&self) -> bool {
        matches!(
            self,
            Effect::Launch(_)
                | Effect::Restart(_)
                | Effect::Install(_)
                | Effect::PickModel(_)
                | Effect::PickAccount(_)
                | Effect::EditConfig
                | Effect::OpenConfig
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Launcher {
    pub screen: Screen,
    pub modal: Option<Modal>,
    pub cursor: usize,
    pub home_cursor: usize,
    /// Shared, so the footer's dry runs of each key copy no rows.
    pub facts: std::rc::Rc<Facts>,
    pub identity: Remote<MeInfo>,
    pub credits: Remote<String>,
    pub today: Option<String>,
    /// The agent to launch once sign-in succeeds.
    pub resume: Option<&'static Agent>,
    /// The account the login in progress is for; None is the active one.
    pub login_for: Option<String>,
    /// The screen the login was started from, where it returns to.
    pub login_from: Screen,
    /// Where the login screen is.
    pub login: Login,
    pub notice: Option<String>,
    pub update: Update,
    /// Unix seconds, from the host.
    pub now: u64,
}

impl Launcher {
    pub fn new(facts: Facts, screen: Screen) -> Launcher {
        Launcher {
            screen,
            modal: None,
            cursor: 0,
            home_cursor: 0,
            facts: std::rc::Rc::new(facts),
            identity: Remote::Loading,
            credits: Remote::Loading,
            today: None,
            resume: None,
            login_for: None,
            login_from: Screen::Home,
            login: Login::Starting,
            notice: None,
            update: Update::Idle,
            now: 0,
        }
    }

    pub fn len(&self) -> usize {
        match self.screen {
            Screen::Home => self.facts.home_rows().len(),
            Screen::Agent(_) => self.fields().len(),
            Screen::Account => self.facts.accounts.len(),
            Screen::Settings => PREFS.len(),
            Screen::Login => 0,
        }
    }

    fn row(&self) -> Option<&AgentRow> {
        match self.screen {
            Screen::Home => match self.home_row() {
                Some(HomeRow::Agent(agent)) => self.facts.row(agent),
                _ => None,
            },
            Screen::Agent(agent) => self.facts.row(agent),
            _ => None,
        }
    }

    pub fn home_row(&self) -> Option<HomeRow> {
        match self.screen {
            Screen::Home => self.facts.home_rows().get(self.cursor).copied(),
            _ => None,
        }
    }

    /// The rows of the agent screen: the install row only while the agent is
    /// missing.
    pub fn fields(&self) -> Vec<Field> {
        match self.screen {
            Screen::Agent(agent) => Field::for_agent(
                agent,
                self.facts.row(agent).is_some_and(|r| r.path.is_some()),
            ),
            _ => Vec::new(),
        }
    }

    pub fn field(&self) -> Option<Field> {
        self.fields().get(self.cursor).copied()
    }

    pub fn pref(&self) -> Option<Pref> {
        match self.screen {
            Screen::Settings => PREFS.get(self.cursor).copied(),
            _ => None,
        }
    }

    fn go(&mut self, screen: Screen) -> Effect {
        if self.screen == Screen::Home {
            self.home_cursor = self.cursor;
        }
        self.cursor = if screen == Screen::Home {
            self.home_cursor
        } else {
            0
        };
        self.screen = screen;
        self.clamp();
        Effect::None
    }

    fn sign_in(&mut self, account: Option<String>) -> Effect {
        if self.screen != Screen::Login {
            self.login_from = self.screen;
        }
        self.go(Screen::Login);
        self.login = Login::Starting;
        self.login_for = account.clone();
        Effect::StartLogin {
            account,
            agent: self.resume,
        }
    }

    /// The gateway refused the active account's key, so only a new sign-in
    /// can help; a retry would be refused again.
    pub fn key_rejected(&self) -> bool {
        fn refused<T>(r: &Remote<T>) -> bool {
            match r {
                Remote::Stale(_, why) | Remote::Failed(why) => {
                    why.contains(crate::http::KEY_REJECTED)
                }
                Remote::Loading | Remote::Ready(_) => false,
            }
        }
        self.facts.signed_in && (refused(&self.identity) || refused(&self.credits))
    }

    /// Whether the config file can take a sign-in: one that cannot be read
    /// would be replaced by it.
    fn config_ok(&self) -> bool {
        self.facts.config_error.is_none()
    }

    fn ask(&mut self, question: String, yes: Effect) -> Effect {
        self.modal = Some(Modal::Confirm { question, yes });
        Effect::None
    }

    /// Look the account up again. What is on screen stays until the answer
    /// comes, so a lookup that fails still leaves the last good figures.
    fn refresh(&mut self) -> Effect {
        if self.identity.value().is_none() {
            self.identity = Remote::Loading;
        }
        if self.credits.value().is_none() {
            self.credits = Remote::Loading;
        }
        Effect::Refresh
    }

    fn clamp(&mut self) {
        self.cursor = self.cursor.min(self.len().saturating_sub(1));
    }
}

/// Whether a key does anything in this state.
pub type When = fn(&Launcher) -> bool;
pub type Act = fn(&mut Launcher) -> Effect;

/// Where a binding's hint shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Show {
    /// Only in the `?` overlay.
    Help,
    /// The footer at full width and the overlay.
    Full,
    /// Every footer and the overlay.
    Always,
}

/// One key on one screen. `when` says whether the key does anything in this
/// state and never changes it, so the footer and the overlay, which show only
/// keys that act, cannot name a dead key. `act` runs only when `when` holds.
pub struct Binding {
    pub screen: ScreenKind,
    pub keys: &'static [Key],
    pub glyph: &'static str,
    pub label: &'static str,
    pub show: Show,
    /// Acts on the cursor row; the line driver takes it as `<key><n>`.
    pub row: bool,
    pub when: When,
    pub act: Act,
}

impl Binding {
    /// Whether this key does anything in `m`.
    pub fn acts(&self, m: &Launcher) -> bool {
        (self.when)(m)
    }
}

#[allow(clippy::too_many_arguments)]
const fn bind(
    screen: ScreenKind,
    keys: &'static [Key],
    glyph: &'static str,
    label: &'static str,
    show: Show,
    row: bool,
    when: When,
    act: Act,
) -> Binding {
    Binding {
        screen,
        keys,
        glyph,
        label,
        show,
        row,
        when,
        act,
    }
}

const ENTER: &[Key] = &[Key::Enter];
const BACK: &[Key] = &[Key::Esc, Key::Left, Key::Char('q')];

fn always(_: &Launcher) -> bool {
    true
}

/// A staged build waits, and the screen is not a login, which a restart
/// would cancel.
fn update_ready(m: &Launcher) -> bool {
    matches!(m.update, Update::Ready { .. }) && m.screen != Screen::Login
}

fn installed(m: &Launcher) -> Option<&'static Agent> {
    m.row().filter(|r| r.path.is_some()).map(|r| r.agent)
}

/// The agent under the cursor when it is installed and finds a key.
fn launchable(m: &Launcher) -> Option<&'static Agent> {
    m.row()
        .filter(|r| r.path.is_some() && r.ready)
        .map(|r| r.agent)
}

/// The installed agent under the cursor that has no key to launch with.
fn unsigned(m: &Launcher) -> Option<&AgentRow> {
    m.row().filter(|r| r.path.is_some() && !r.ready)
}

fn missing(m: &Launcher) -> Option<&'static Agent> {
    m.row().filter(|r| r.path.is_none()).map(|r| r.agent)
}

fn offer_install(m: &mut Launcher, agent: &'static Agent) -> Effect {
    m.ask(
        format!("Install {}? This runs: {}", agent.name, agent.install),
        Effect::Install(agent),
    )
}

fn edit_field_when(m: &Launcher) -> bool {
    match m.field() {
        Some(Field::Install) => m.row().is_some_and(|r| r.path.is_none()),
        field => field.is_some(),
    }
}

fn edit_field(m: &mut Launcher) -> Effect {
    let Screen::Agent(agent) = m.screen else {
        return Effect::None;
    };
    let (Some(row), Some(field)) = (m.facts.row(agent).cloned(), m.field()) else {
        return Effect::None;
    };
    let flip = |on: bool| Effect::Set(field.setting(agent).unwrap(), Some(on_off(!on).into()));
    match field {
        Field::Model | Field::Role(_) | Field::Tier(_) => Effect::PickModel(field.setting(agent)),
        Field::Account => Effect::PickAccount(agent),
        Field::Args => {
            let text = if row.args.is_own() {
                row.args.text().to_string()
            } else {
                String::new()
            };
            m.modal = Some(Modal::Input {
                field: InputField::Args(agent),
                text,
            });
            Effect::None
        }
        Field::Yolo => flip(row.yolo.text() == "on"),
        Field::Exacto => flip(row.exacto),
        Field::Tools => flip(row.tools),
        Field::Context1m => flip(row.context_1m),
        Field::Install => offer_install(m, agent),
    }
}

fn reset_field_when(m: &Launcher) -> bool {
    let Screen::Agent(agent) = m.screen else {
        return false;
    };
    let (Some(row), Some(field)) = (m.facts.row(agent), m.field()) else {
        return false;
    };
    match field {
        Field::Model => row.model.is_own(),
        Field::Role(role) => row
            .team
            .iter()
            .any(|(r, v)| *r == role && v.as_ref().is_some_and(Value::is_own)),
        Field::Account => row.account.is_own(),
        Field::Args => row.args.is_own(),
        Field::Yolo => row.yolo.is_own(),
        Field::Exacto => row.exacto,
        Field::Tools => row.tools,
        Field::Context1m => row.context_1m,
        Field::Tier(t) => row.tiers.iter().any(|(x, v)| *x == t && v.is_own()),
        Field::Install => false,
    }
}

fn reset_field(m: &mut Launcher) -> Effect {
    let Screen::Agent(agent) = m.screen else {
        return Effect::None;
    };
    match m.field().and_then(|f| f.setting(agent)) {
        Some(setting) => Effect::Set(setting, None),
        None => Effect::None,
    }
}

fn runs_a_team(m: &Launcher) -> bool {
    matches!(m.screen, Screen::Agent(agent) if team::supports(agent.id))
}

fn suggest_team(m: &mut Launcher) -> Effect {
    let Screen::Agent(agent) = m.screen else {
        return Effect::None;
    };
    m.notice = Some("Asking the gateway for a team…".into());
    Effect::SuggestTeam(agent)
}

fn edit_pref(m: &mut Launcher) -> Effect {
    let f = &m.facts;
    match m.pref() {
        None => Effect::None,
        Some(Pref::Model) => Effect::PickModel(None),
        Some(Pref::Agent) => {
            // WHY: a cycle over rows that re-sort around the chosen agent
            // never reached the third one, so the user picks from a list.
            let mut options: Vec<Option<String>> = vec![None];
            options.extend(
                f.rows
                    .iter()
                    .filter(|r| r.path.is_some())
                    .map(|r| Some(r.agent.id.to_string())),
            );
            let at = options
                .iter()
                .position(|c| *c == f.default_agent)
                .unwrap_or(0);
            m.modal = Some(Modal::Pick { options, at });
            Effect::None
        }
        Some(Pref::AutoUpdate) => Effect::Set(
            Setting::UpdateAuto,
            Some((!f.auto_update.unwrap_or(true)).to_string()),
        ),
        Some(Pref::Channel) => {
            let next = if f.channel.as_deref() == Some("beta") {
                "stable"
            } else {
                "beta"
            };
            // WHY: one stray Enter must not move updates to beta.
            let question = format!(
                "Change the update channel from {} to {next}? y/n",
                f.channel.as_deref().unwrap_or("stable")
            );
            m.ask(
                question,
                Effect::Set(Setting::UpdateChannel, Some(next.into())),
            )
        }
        Some(Pref::Mcp) => {
            let next = match f.mcp_auto {
                None => Some("true".to_string()),
                Some(true) => Some("false".to_string()),
                Some(false) => None,
            };
            Effect::Set(Setting::McpAuto, next)
        }
        Some(Pref::ConfigFile) => Effect::EditConfig,
    }
}

fn reset_pref_when(m: &Launcher) -> bool {
    let f = &m.facts;
    match m.pref() {
        Some(Pref::Agent) => f.default_agent.is_some(),
        Some(Pref::AutoUpdate) => f.auto_update.is_some(),
        Some(Pref::Channel) => f.channel.is_some(),
        Some(Pref::Mcp) => f.mcp_auto.is_some(),
        Some(Pref::Model | Pref::ConfigFile) | None => false,
    }
}

fn reset_pref(m: &mut Launcher) -> Effect {
    match m.pref().and_then(Pref::setting) {
        Some(setting) => Effect::Set(setting, None),
        None => Effect::None,
    }
}

fn move_by(m: &mut Launcher, up: bool) -> Effect {
    let last = m.len().saturating_sub(1);
    m.cursor = if up {
        m.cursor.saturating_sub(1)
    } else {
        (m.cursor + 1).min(last)
    };
    Effect::None
}

fn ask_logout(m: &mut Launcher) -> Effect {
    let Some(row) = m.facts.accounts.get(m.cursor) else {
        return Effect::None;
    };
    let name = row.name.clone();
    m.ask(
        format!("Log out of {name}? Its key is removed from this machine."),
        Effect::Logout(name),
    )
}

/// Sign in the account under the cursor. Its key is replaced, so a key that
/// is there asks first.
fn sign_in_row(m: &mut Launcher) -> Effect {
    let Some(row) = m.facts.accounts.get(m.cursor) else {
        return Effect::None;
    };
    let name = row.name.clone();
    if row.has_key {
        let question = format!("Replace the key of \"{name}\"? y/n");
        let yes = Effect::StartLogin {
            account: Some(name),
            agent: None,
        };
        m.ask(question, yes)
    } else {
        m.sign_in(Some(name))
    }
}

fn ask_remove(m: &mut Launcher) -> Effect {
    let Some(row) = m.facts.accounts.get(m.cursor) else {
        return Effect::None;
    };
    let name = row.name.clone();
    m.ask(
        format!("Remove \"{name}\"? It holds no key."),
        Effect::RemoveAccount(name),
    )
}

fn on_missing(m: &Launcher) -> bool {
    m.home_row() == Some(HomeRow::Missing)
}

fn has_missing_row(m: &Launcher) -> bool {
    m.screen == Screen::Home && m.facts.home_rows().contains(&HomeRow::Missing)
}

/// Show or hide the agents that are not installed, and save the choice. A
/// cursor on an agent that goes out of sight lands on the toggle row.
fn toggle_missing(m: &mut Launcher) -> Effect {
    let was = m.home_row();
    let show = !m.facts.show_uninstalled;
    std::rc::Rc::make_mut(&mut m.facts).show_uninstalled = show;
    let rows = m.facts.home_rows();
    m.cursor = was
        .and_then(|w| rows.iter().position(|r| *r == w))
        .or_else(|| rows.iter().position(|r| *r == HomeRow::Missing))
        .unwrap_or(0);
    Effect::Set(Setting::ShowUninstalled, show.then(|| "true".into()))
}

fn shortcut(m: &Launcher) -> Option<Shortcut> {
    match m.home_row() {
        Some(HomeRow::Shortcut(s)) => Some(s),
        _ => None,
    }
}

fn open_shortcut(m: &mut Launcher) -> Effect {
    match shortcut(m) {
        Some(Shortcut::Account) => m.go(Screen::Account),
        Some(Shortcut::Model) => Effect::PickModel(None),
        Some(Shortcut::Config) => m.go(Screen::Settings),
        None => Effect::None,
    }
}

fn open_input(m: &mut Launcher, field: InputField) -> Effect {
    m.modal = Some(Modal::Input {
        field,
        text: String::new(),
    });
    Effect::None
}

use Key::{Char, Ctrl};
use ScreenKind as S;

/// Every key the launcher answers, by screen. `update`, the footer and the
/// `?` overlay all read this one table. Two keys on one screen never both
/// act in the same state, so the order of rows does not matter.
pub static KEYS: &[Binding] = &[
    bind(
        S::Home,
        ENTER,
        "↵",
        "launch",
        Show::Always,
        true,
        |m| launchable(m).is_some(),
        |m| launchable(m).map_or(Effect::None, Effect::Launch),
    ),
    bind(
        S::Home,
        ENTER,
        "↵",
        "sign in and launch",
        Show::Always,
        true,
        |m| m.config_ok() && unsigned(m).is_some(),
        |m| {
            // WHY: sign in the account the agent launches with, which is its
            // own binding when it has one, never the active account's.
            let Some((agent, account)) = unsigned(m).map(|r| {
                let account = r.account.is_own().then(|| r.account.text().to_string());
                (r.agent, account)
            }) else {
                return Effect::None;
            };
            m.resume = Some(agent);
            m.sign_in(account)
        },
    ),
    bind(
        S::Home,
        ENTER,
        "↵",
        "edit config",
        Show::Help,
        true,
        |m| !m.config_ok() && installed(m).is_some(),
        |m| m.go(Screen::Settings),
    ),
    bind(
        S::Home,
        &[Char('e')],
        "e",
        "edit",
        Show::Always,
        false,
        |m| !m.config_ok(),
        |_| Effect::EditConfig,
    ),
    bind(
        S::Home,
        ENTER,
        "↵",
        "install",
        Show::Always,
        true,
        |m| missing(m).is_some(),
        |m| missing(m).map_or(Effect::None, |agent| offer_install(m, agent)),
    ),
    bind(
        S::Home,
        ENTER,
        "↵",
        "show not installed",
        Show::Always,
        true,
        |m| on_missing(m) && !m.facts.show_uninstalled,
        toggle_missing,
    ),
    bind(
        S::Home,
        ENTER,
        "↵",
        "hide not installed",
        Show::Always,
        true,
        |m| on_missing(m) && m.facts.show_uninstalled,
        toggle_missing,
    ),
    bind(
        S::Home,
        ENTER,
        "↵",
        "open",
        Show::Always,
        true,
        |m| shortcut(m).is_some(),
        open_shortcut,
    ),
    bind(
        S::Home,
        &[Char('i')],
        "i",
        "show not installed",
        Show::Help,
        false,
        |m| has_missing_row(m) && !m.facts.show_uninstalled,
        toggle_missing,
    ),
    bind(
        S::Home,
        &[Char('i')],
        "i",
        "hide not installed",
        Show::Help,
        false,
        |m| has_missing_row(m) && m.facts.show_uninstalled,
        toggle_missing,
    ),
    bind(
        S::Home,
        &[Char('l')],
        "l",
        "sign in",
        Show::Full,
        false,
        |m| m.config_ok() && !m.facts.signed_in,
        |m| m.sign_in(None),
    ),
    bind(
        S::Home,
        &[Char('l')],
        "l",
        "sign in again",
        Show::Full,
        false,
        |m| m.config_ok() && m.key_rejected(),
        |m| m.sign_in(None),
    ),
    bind(
        S::Home,
        &[Char('m')],
        "m",
        "model",
        Show::Always,
        true,
        |m| m.row().is_some(),
        |m| {
            m.row().map_or(Effect::None, |r| {
                Effect::PickModel(Some(Setting::Model(r.agent.id.into())))
            })
        },
    ),
    bind(
        S::Home,
        &[Char('c'), Key::Right],
        "c",
        "configure",
        Show::Full,
        true,
        |m| m.row().is_some(),
        |m| match m.row().map(|r| r.agent) {
            Some(agent) => m.go(Screen::Agent(agent)),
            None => Effect::None,
        },
    ),
    bind(
        S::Home,
        &[Char('a')],
        "a",
        "account",
        Show::Full,
        false,
        always,
        |m| m.go(Screen::Account),
    ),
    bind(
        S::Home,
        &[Char('r')],
        "r",
        "retry the account lookup",
        Show::Help,
        false,
        |m| m.facts.signed_in,
        |m| m.refresh(),
    ),
    bind(
        S::Home,
        &[Char('s')],
        "s",
        "settings",
        Show::Full,
        false,
        always,
        |m| m.go(Screen::Settings),
    ),
    bind(
        S::Agent,
        ENTER,
        "↵",
        "edit",
        Show::Always,
        true,
        edit_field_when,
        edit_field,
    ),
    bind(
        S::Agent,
        &[Char('x')],
        "x",
        "reset",
        Show::Always,
        true,
        reset_field_when,
        reset_field,
    ),
    bind(
        S::Agent,
        &[Char('s')],
        "s",
        "suggest a team",
        Show::Full,
        false,
        runs_a_team,
        suggest_team,
    ),
    bind(
        S::Account,
        ENTER,
        "↵",
        "switch",
        Show::Always,
        true,
        |m| {
            m.facts
                .accounts
                .get(m.cursor)
                .is_some_and(|a| a.name != m.facts.active)
        },
        |m| match m.facts.accounts.get(m.cursor) {
            Some(a) => Effect::SwitchAccount(a.name.clone()),
            None => Effect::None,
        },
    ),
    bind(
        S::Account,
        &[Char('n')],
        "n",
        "add",
        Show::Full,
        false,
        |m| m.config_ok(),
        |m| open_input(m, InputField::AccountName),
    ),
    bind(
        S::Account,
        &[Char('l')],
        "l",
        "sign in",
        Show::Always,
        true,
        |m| m.config_ok() && m.facts.accounts.get(m.cursor).is_some_and(|a| !a.has_key),
        sign_in_row,
    ),
    bind(
        S::Account,
        &[Char('l')],
        "l",
        "sign in",
        Show::Always,
        false,
        |m| m.config_ok() && m.facts.accounts.is_empty(),
        |m| m.sign_in(None),
    ),
    bind(
        S::Account,
        &[Char('l')],
        "l",
        "replace key",
        Show::Help,
        true,
        |m| m.config_ok() && m.facts.accounts.get(m.cursor).is_some_and(|a| a.has_key),
        sign_in_row,
    ),
    bind(
        S::Account,
        &[Char('x')],
        "x",
        "remove",
        Show::Always,
        true,
        |m| {
            m.facts.accounts.len() > 1 && m.facts.accounts.get(m.cursor).is_some_and(|a| !a.has_key)
        },
        ask_remove,
    ),
    bind(
        S::Account,
        &[Char('x')],
        "x",
        "log out",
        Show::Always,
        true,
        |m| m.facts.accounts.get(m.cursor).is_some_and(|a| a.has_key),
        ask_logout,
    ),
    bind(
        S::Account,
        &[Char('r')],
        "r",
        "refresh",
        Show::Full,
        false,
        |m| m.facts.signed_in,
        |m| m.refresh(),
    ),
    bind(
        S::Account,
        &[Char('d')],
        "d",
        "dashboard",
        Show::Full,
        false,
        always,
        |_| Effect::OpenDashboard,
    ),
    // WHY: Enter on a setting always edits it, whether that opens a list, flips
    // a value or opens the file; one verb tells the user nothing to learn.
    bind(
        S::Settings,
        ENTER,
        "↵",
        "edit",
        Show::Always,
        true,
        |m| m.pref().is_some(),
        edit_pref,
    ),
    bind(
        S::Settings,
        &[Char('x')],
        "x",
        "reset",
        Show::Full,
        true,
        reset_pref_when,
        reset_pref,
    ),
    bind(
        S::Settings,
        &[Char('e')],
        "e",
        "editor",
        Show::Always,
        false,
        always,
        |_| Effect::EditConfig,
    ),
    bind(
        S::Settings,
        &[Char('o')],
        "o",
        "open",
        Show::Always,
        false,
        always,
        |_| Effect::OpenConfig,
    ),
    bind(
        S::Login,
        ENTER,
        "↵",
        "try again",
        Show::Always,
        false,
        |m| matches!(m.login, Login::Failed(_)),
        |m| {
            let account = m.login_for.clone();
            m.sign_in(account)
        },
    ),
    bind(
        S::Login,
        &[Char('p')],
        "p",
        "paste a key",
        Show::Always,
        false,
        always,
        |m| open_input(m, InputField::Key),
    ),
    bind(
        S::Login,
        BACK,
        "esc",
        "cancel",
        Show::Always,
        false,
        always,
        |m| {
            m.resume = None;
            m.go(m.login_from);
            Effect::CancelLogin
        },
    ),
    bind(
        S::Agent,
        BACK,
        "esc",
        "back",
        Show::Always,
        false,
        always,
        |m| m.go(Screen::Home),
    ),
    bind(
        S::Account,
        BACK,
        "esc",
        "back",
        Show::Always,
        false,
        always,
        |m| m.go(Screen::Home),
    ),
    bind(
        S::Settings,
        BACK,
        "esc",
        "back",
        Show::Always,
        false,
        always,
        |m| m.go(Screen::Home),
    ),
    bind(
        S::Any,
        &[Key::Up, Char('k'), Ctrl('p')],
        "↑↓",
        "move",
        Show::Help,
        false,
        always,
        |m| move_by(m, true),
    ),
    bind(
        S::Any,
        &[Key::Down, Char('j'), Ctrl('n')],
        "↑↓",
        "move",
        Show::Help,
        false,
        always,
        |m| move_by(m, false),
    ),
    bind(
        S::Any,
        &[Char('?')],
        "?",
        "keys",
        Show::Always,
        false,
        always,
        |m| {
            m.modal = Some(Modal::Help { at: 0 });
            Effect::None
        },
    ),
    bind(
        S::Any,
        &[Char('U')],
        "U",
        "restart to apply",
        Show::Always,
        false,
        update_ready,
        |m| Effect::Restart(m.screen),
    ),
    // WHY: Esc is how you leave a screen or a question, so on Home it does
    // nothing; one Esc too many must never close the launcher.
    bind(
        S::Home,
        &[Char('q')],
        "q",
        "quit",
        Show::Always,
        false,
        always,
        |_| Effect::Quit,
    ),
    bind(
        S::Any,
        &[Ctrl('c'), Ctrl('d')],
        "ctrl-c",
        "quit",
        Show::Help,
        false,
        always,
        |_| Effect::Quit,
    ),
];

/// The bindings of the screen `m` is on, in table order.
pub fn bindings(m: &Launcher) -> impl Iterator<Item = &'static Binding> {
    let kind = m.screen.kind();
    KEYS.iter()
        .filter(move |b| b.screen == kind || b.screen == ScreenKind::Any)
}

/// No I/O: the next state, and what the host should do.
pub fn update(m: &mut Launcher, msg: Msg) -> Effect {
    match msg {
        Msg::Key(key) => {
            // WHY: `?` shows the whole text of a notice the page cut to a line.
            if key != Key::Char('?') {
                m.notice = None;
            }
            on_key(m, key)
        }
        Msg::Reloaded(facts) => {
            let was = m.facts.signed_in;
            // WHY: a reload can re-sort the rows, so the cursor follows its
            // agent; the next Enter must launch what the user pointed at.
            let on_home = m.screen == Screen::Home;
            let at = if on_home { m.cursor } else { m.home_cursor };
            let pointed = m.facts.home_rows().get(at).copied();
            m.facts = std::rc::Rc::new(facts);
            let rows = m.facts.home_rows();
            // An agent that went out of sight leaves the cursor on the row
            // that would show it.
            let found = pointed.and_then(|p| {
                rows.iter()
                    .position(|r| *r == p)
                    .or_else(|| rows.iter().position(|r| *r == HomeRow::Missing))
            });
            if let Some(i) = found {
                if on_home {
                    m.cursor = i;
                } else {
                    m.home_cursor = i;
                }
            }
            m.home_cursor = m.home_cursor.min(rows.len().saturating_sub(1));
            m.clamp();
            // The agent the user signed in for starts once it finds a key,
            // whichever account that key belongs to.
            if let Some(agent) = m.resume {
                if m.facts.row(agent).is_some_and(|r| r.ready) {
                    m.resume = None;
                    return Effect::Launch(agent);
                }
                if m.screen != Screen::Login {
                    m.resume = None;
                }
            }
            if !m.facts.signed_in {
                if was {
                    // WHY: Account is where a log out happens and Settings is
                    // where a broken file is fixed; leaving either hides what
                    // the user just did.
                    if !matches!(m.screen, Screen::Account | Screen::Settings) {
                        m.go(Screen::Home);
                    }
                    // Nothing of the account that left stays on screen.
                    m.identity = Remote::Loading;
                    m.credits = Remote::Loading;
                }
                return Effect::None;
            }
            if was {
                Effect::None
            } else {
                m.refresh()
            }
        }
        Msg::Identity(identity) => {
            m.identity = identity;
            Effect::None
        }
        Msg::Credits(credits) => {
            m.credits = credits;
            Effect::None
        }
        Msg::Today(today) => {
            m.today = today;
            Effect::None
        }
        Msg::Notice(text) => {
            // WHY: an error from a command carries its exit-code tag; the tag
            // is for the exit status, never for the screen.
            m.notice = Some(crate::exit::classify(&text).1);
            Effect::None
        }
        Msg::Tick(now) => {
            m.now = now;
            Effect::None
        }
        Msg::Suggested(agent, team) => {
            // The answer can come after the user has moved on.
            if m.screen != Screen::Agent(agent) || m.modal.is_some() {
                return Effect::None;
            }
            m.notice = None;
            let picks: Vec<String> = team
                .members()
                .map(|(role, id)| format!("{} {id}", role.name()))
                .collect();
            let question = format!(
                "Use this team for {}? {}. Paid models spend credits. y/n",
                agent.name,
                picks.join(" · ")
            );
            m.ask(question, Effect::SetTeam(agent, team))
        }
        Msg::Update(update) => {
            m.update = update;
            Effect::None
        }
        Msg::DeviceStarted(device) => {
            if m.screen == Screen::Login {
                m.login = Login::Waiting(device);
            }
            Effect::None
        }
        Msg::DeviceDone(done) => {
            if m.screen == Screen::Login {
                match done {
                    Ok(account) => {
                        m.go(m.login_from);
                        m.notice = Some(format!("Signed in to \"{account}\"."));
                    }
                    Err(err) => m.login = Login::Failed(crate::exit::classify(&err).1),
                }
            }
            Effect::None
        }
    }
}

fn on_key(m: &mut Launcher, key: Key) -> Effect {
    if let Some(modal) = m.modal.take() {
        return on_modal(m, modal, key);
    }
    match bindings(m).find(|b| b.keys.contains(&key) && b.acts(m)) {
        Some(b) => (b.act)(m),
        None => Effect::None,
    }
}

/// How many keys the `?` overlay lists in this state.
fn help_len(m: &Launcher) -> usize {
    crate::sort::set(
        bindings(m)
            .filter(|b| b.acts(m))
            .map(|b| (b.glyph, b.label)),
    )
    .len()
}

fn on_modal(m: &mut Launcher, modal: Modal, key: Key) -> Effect {
    match (modal, key) {
        (_, Ctrl('c' | 'd')) => Effect::Quit,
        (Modal::Help { at }, key) => {
            let last = help_len(m).saturating_sub(1);
            match key {
                Key::Up | Char('k') | Ctrl('p') => {
                    m.modal = Some(Modal::Help {
                        at: at.saturating_sub(1),
                    });
                }
                Key::Down | Char('j') | Ctrl('n') => {
                    m.modal = Some(Modal::Help {
                        at: (at + 1).min(last),
                    });
                }
                _ => {}
            }
            Effect::None
        }
        (Modal::Pick { options, at }, key) => match key {
            Key::Up | Char('k') | Ctrl('p') => {
                m.modal = Some(Modal::Pick {
                    options,
                    at: at.saturating_sub(1),
                });
                Effect::None
            }
            Key::Down | Char('j') | Ctrl('n') => {
                let at = (at + 1).min(options.len().saturating_sub(1));
                m.modal = Some(Modal::Pick { options, at });
                Effect::None
            }
            Key::Enter => options.get(at).cloned().map_or(Effect::None, |value| {
                Effect::Set(Setting::DefaultAgent, value)
            }),
            Key::Esc | Key::Left | Char('q') => Effect::None,
            _ => {
                m.modal = Some(Modal::Pick { options, at });
                Effect::None
            }
        },
        // WHY: only an explicit y runs a command or removes a key; Enter, the
        // key a user is already pressing, must never answer yes.
        (Modal::Confirm { yes, .. }, Char('y' | 'Y')) => match yes {
            // The question came before the login screen, so open it now.
            Effect::StartLogin { account, .. } => m.sign_in(account),
            yes => yes,
        },
        (Modal::Confirm { .. }, Key::Enter | Key::Esc | Char('n' | 'N' | 'q')) => Effect::None,
        (Modal::Input { field, text }, Key::Enter) => match field {
            InputField::Args(agent) => {
                Effect::Set(Setting::Args(agent.id.into()), nonempty(Some(&text)))
            }
            InputField::Key => match nonempty(Some(&text)) {
                Some(key) => {
                    m.login = Login::Starting;
                    Effect::PasteKey {
                        key,
                        account: m.login_for.clone(),
                        agent: m.resume,
                    }
                }
                None => Effect::None,
            },
            InputField::AccountName => {
                let name = text.trim().to_string();
                if m.facts.accounts.iter().any(|a| a.name == name) {
                    // A sign-in replaces the key, so ask before the browser opens.
                    let question = format!("Replace the key of \"{name}\"? y/n");
                    let yes = Effect::StartLogin {
                        account: Some(name),
                        agent: m.resume,
                    };
                    m.ask(question, yes)
                } else if crate::config::valid_account_name(&name) {
                    m.sign_in(Some(name))
                } else {
                    m.notice = Some(format!(
                        "\"{name}\" is not an account name: use letters, digits, - and _."
                    ));
                    Effect::None
                }
            }
        },
        (Modal::Input { .. }, Key::Esc) => Effect::None,
        (Modal::Input { field, mut text }, Char(c)) => {
            text.push(c);
            m.modal = Some(Modal::Input { field, text });
            Effect::None
        }
        (Modal::Input { field, mut text }, Key::Backspace) => {
            text.pop();
            m.modal = Some(Modal::Input { field, text });
            Effect::None
        }
        (modal, _) => {
            m.modal = Some(modal);
            Effect::None
        }
    }
}

/// What came of an effect.
pub enum Flow {
    Continue(Vec<Msg>),
    Exit(i32),
}

/// How a worker thread tells the driver that it has something to report, so
/// the driver can sleep until a key or a report instead of looking every few
/// milliseconds. Cheap to clone. Ringing one that nobody listens to does
/// nothing.
#[derive(Clone, Default)]
pub struct Wake(Option<std::sync::Arc<dyn Fn() + Send + Sync>>);

#[cfg_attr(not(feature = "native"), allow(dead_code))]
impl Wake {
    pub fn new(ring: impl Fn() + Send + Sync + 'static) -> Self {
        Wake(Some(std::sync::Arc::new(ring)))
    }

    pub fn ring(&self) {
        if let Some(ring) = &self.0 {
            ring();
        }
    }

    /// Whether ringing reaches a driver.
    pub fn is_armed(&self) -> bool {
        self.0.is_some()
    }
}

/// Runs effects and reports what changed. `cmd::menu` is the real one.
pub trait Host {
    fn run(&mut self, effect: Effect) -> Result<Flow, String>;
    /// Reports that arrived since the last call, such as credits.
    fn poll(&mut self) -> Vec<Msg>;
    /// How long the driver may sleep waiting for a key before it asks `poll`
    /// again. A key always ends the sleep, and so does a ring of the `Wake`
    /// the driver gave to `set_wake`, so this only bounds the news that comes
    /// by the clock. The default is a quick poll.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    fn wait(&self) -> std::time::Duration {
        std::time::Duration::from_millis(50)
    }
    /// The way for a worker to end the driver's sleep. A host with no workers
    /// ignores it.
    #[cfg_attr(not(feature = "native"), allow(dead_code))]
    fn set_wake(&mut self, _wake: Wake) {}
}

/// Feed one message, run the effects it leads to, and return the exit code
/// once the launcher is done. `leave` runs before an effect that needs the
/// real terminal.
pub fn feed(
    m: &mut Launcher,
    host: &mut dyn Host,
    msg: Msg,
    leave: &mut dyn FnMut(),
) -> Result<Option<i32>, String> {
    let mut queue = VecDeque::from([msg]);
    while let Some(msg) = queue.pop_front() {
        match update(m, msg) {
            Effect::None => {}
            Effect::Quit => return Ok(Some(0)),
            effect => {
                if effect.needs_terminal() && !effect.keeps_screen() {
                    leave();
                }
                match host.run(effect)? {
                    Flow::Exit(code) => return Ok(Some(code)),
                    Flow::Continue(msgs) => queue.extend(msgs),
                }
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::frames::fixture;
    use super::*;

    fn press(m: &mut Launcher, key: Key) -> Effect {
        update(m, Msg::Key(key))
    }

    fn agent(id: &str) -> &'static Agent {
        crate::agents::agent(id).unwrap()
    }

    fn on(screen: Screen) -> Launcher {
        let mut m = fixture(true);
        m.screen = screen;
        m
    }

    fn cursor_on(m: &mut Launcher, field: Field) {
        m.cursor = m.fields().iter().position(|f| *f == field).unwrap();
    }

    #[test]
    fn home_keys() {
        let mut m = fixture(true);
        assert_eq!(press(&mut m, Key::Enter), Effect::Launch(agent("claude")));
        assert_eq!(
            press(&mut m, Char('m')),
            Effect::PickModel(Some(Setting::Model("claude".into())))
        );
        assert_eq!(
            press(&mut m, Char('l')),
            Effect::None,
            "signed in: l does nothing"
        );
        for (key, screen) in [
            (Char('c'), Screen::Agent(agent("claude"))),
            (Key::Right, Screen::Agent(agent("claude"))),
            (Char('a'), Screen::Account),
            (Char('s'), Screen::Settings),
        ] {
            let mut m = fixture(true);
            press(&mut m, key);
            assert_eq!(m.screen, screen, "{key:?}");
        }
        for key in [Char('q'), Ctrl('c'), Ctrl('d')] {
            assert_eq!(press(&mut fixture(true), key), Effect::Quit, "{key:?}");
        }
    }

    #[test]
    fn u_restarts_into_the_staged_build_only_when_one_is_ready() {
        let ready = Update::Ready {
            version: "0.1.47".into(),
        };
        let failed = Update::Failed {
            reason: "no".into(),
        };
        for (update, screen, want) in [
            (Update::Idle, Screen::Home, Effect::None),
            (failed, Screen::Home, Effect::None),
            (ready.clone(), Screen::Home, Effect::Restart(Screen::Home)),
            (
                ready.clone(),
                Screen::Account,
                Effect::Restart(Screen::Account),
            ),
            (
                ready.clone(),
                Screen::Agent(agent("claude")),
                Effect::Restart(Screen::Agent(agent("claude"))),
            ),
            // WHY: a restart would cancel the login the user is in the middle of.
            (ready.clone(), Screen::Login, Effect::None),
        ] {
            let mut m = on(screen);
            update_to(&mut m, update.clone());
            assert_eq!(press(&mut m, Char('U')), want, "{update:?} on {screen:?}");
        }
        assert!(Effect::Restart(Screen::Home).needs_terminal());
        // WHY: leaving the alternate screen for a picker flashed the shell.
        assert!(Effect::PickModel(None).keeps_screen());
        assert!(Effect::PickAccount(agent("claude")).keeps_screen());
        assert!(!Effect::Launch(agent("claude")).keeps_screen());
        assert!(!Effect::Restart(Screen::Home).keeps_screen());
        // WHY: a key typed into a question belongs to the question.
        let mut m = fixture(true);
        update_to(&mut m, ready);
        m.modal = Some(Modal::Input {
            field: InputField::Key,
            text: String::new(),
        });
        assert_eq!(press(&mut m, Char('U')), Effect::None);
    }

    fn update_to(m: &mut Launcher, update: Update) {
        super::update(m, Msg::Update(update));
    }

    #[test]
    fn a_screen_names_itself_so_a_restart_reopens_it() {
        let mut screens = vec![Screen::Home, Screen::Account, Screen::Settings];
        screens.extend(AGENTS.iter().map(Screen::Agent));
        for screen in screens {
            assert_eq!(Screen::named(&screen.name()), Some(screen), "{screen:?}");
        }
        assert_eq!(Screen::named(&Screen::Login.name()), Some(Screen::Home));
    }

    #[test]
    fn esc_never_quits_the_launcher() {
        // WHY: Esc, Esc from a sub-screen used to close the whole launcher.
        let mut m = on(Screen::Settings);
        assert_eq!(press(&mut m, Key::Esc), Effect::None);
        assert_eq!(press(&mut m, Key::Esc), Effect::None);
        assert_eq!(m.screen, Screen::Home, "the first Esc went back");
        assert_eq!(m.modal, None);
    }

    #[test]
    fn enter_signed_out_signs_in_then_launches_that_agent() {
        let mut m = fixture(false);
        press(&mut m, Key::Down);
        // WHY: the agent the user chose rides along, so the sign-in saves it
        // and not the command line's `menu`.
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::StartLogin {
                account: None,
                agent: Some(agent("opencode"))
            }
        );
        assert_eq!((m.screen, &m.login), (Screen::Login, &Login::Starting));
        assert_eq!(m.resume, Some(agent("opencode")));
        let device = Device {
            uri: "https://anyrouter.dev/cli/device?code=ABCD-EFGH".into(),
            code: "ABCD-EFGH".into(),
            opened: false,
            expires_at: 600,
        };
        update(&mut m, Msg::DeviceStarted(device.clone()));
        assert_eq!(m.login, Login::Waiting(device));
        update(&mut m, Msg::DeviceDone(Ok("default".into())));
        assert_eq!(m.screen, Screen::Home);
        let signed_in = (*fixture(true).facts).clone();
        assert_eq!(
            update(&mut m, Msg::Reloaded(signed_in.clone())),
            Effect::Launch(agent("opencode"))
        );
        assert_eq!(m.resume, None);
        let mut m = fixture(false);
        assert_eq!(
            press(&mut m, Char('l')),
            Effect::StartLogin {
                account: None,
                agent: None
            }
        );
        update(&mut m, Msg::DeviceDone(Ok("default".into())));
        assert_eq!(update(&mut m, Msg::Reloaded(signed_in)), Effect::Refresh);
        assert_eq!(m.credits, Remote::Loading);
    }

    #[test]
    fn replacing_an_existing_accounts_key_takes_only_y() {
        let mut m = on(Screen::Account);
        let name = m.facts.accounts[0].name.clone();
        m.modal = Some(Modal::Input {
            field: InputField::AccountName,
            text: name.clone(),
        });
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        assert!(matches!(m.modal, Some(Modal::Confirm { .. })));
        assert_eq!(press(&mut m, Key::Enter), Effect::None, "enter is not yes");
        assert!(m.modal.is_none());
        m.modal = Some(Modal::Input {
            field: InputField::AccountName,
            text: name.clone(),
        });
        press(&mut m, Key::Enter);
        assert_eq!(
            press(&mut m, Char('y')),
            Effect::StartLogin {
                account: Some(name),
                agent: None
            }
        );
        assert_eq!(m.screen, Screen::Login);
    }

    #[test]
    fn a_failed_or_cancelled_sign_in_forgets_the_agent_it_was_for() {
        let mut m = fixture(false);
        press(&mut m, Key::Enter);
        update(
            &mut m,
            Msg::DeviceDone(Err("Device login was denied.".into())),
        );
        assert_eq!(
            (m.screen, &m.login),
            (
                Screen::Login,
                &Login::Failed("Device login was denied.".into())
            )
        );
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::StartLogin {
                // WHY: claude is bound to `work`, so that is the account to sign in.
                account: Some("work".into()),
                agent: Some(agent("claude"))
            },
            "enter tries again, still for the agent the user picked"
        );
        assert_eq!(press(&mut m, Key::Esc), Effect::CancelLogin);
        assert_eq!((m.screen, m.resume), (Screen::Home, None));
        let late = Device {
            uri: String::new(),
            code: "LATE".into(),
            opened: false,
            expires_at: 0,
        };
        update(&mut m, Msg::DeviceStarted(late));
        assert_eq!(
            m.screen,
            Screen::Home,
            "a late report does not reopen the login"
        );
    }

    #[test]
    fn a_pasted_key_is_submitted_and_never_kept_on_screen() {
        let mut m = fixture(false);
        press(&mut m, Char('l'));
        press(&mut m, Char('p'));
        for c in "sk-ar-v1-pasted".chars() {
            press(&mut m, Char(c));
        }
        let caps = crate::term::Caps::detect(&Default::default(), true, 80, 24);
        let frame = view::view(&m, &caps, 80, 24).plain();
        assert!(!frame.contains("pasted"), "{frame}");
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::PasteKey {
                key: "sk-ar-v1-pasted".into(),
                account: None,
                agent: None
            }
        );
        assert_eq!((m.screen, &m.login), (Screen::Login, &Login::Starting));
    }

    #[test]
    fn add_account_checks_the_name_then_signs_it_in() {
        let mut m = on(Screen::Account);
        press(&mut m, Char('n'));
        for c in "two words".chars() {
            press(&mut m, Char(c));
        }
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        assert!(m.notice.is_some());
        press(&mut m, Char('n'));
        for c in "team".chars() {
            press(&mut m, Char(c));
        }
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::StartLogin {
                account: Some("team".into()),
                agent: None
            }
        );
        assert_eq!(m.login_for.as_deref(), Some("team"));
        // WHY: a key pasted after the device login failed is still for team,
        // never the active account's key.
        update(&mut m, Msg::DeviceDone(Err("Device login expired.".into())));
        press(&mut m, Char('p'));
        press(&mut m, Char('k'));
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::PasteKey {
                key: "k".into(),
                account: Some("team".into()),
                agent: None
            }
        );
    }

    #[test]
    fn add_account_with_a_taken_name_asks_before_replacing_its_key() {
        // WHY: typing the name of a working account must not silently swap
        // its key for the new one.
        let mut m = on(Screen::Account);
        press(&mut m, Char('n'));
        for c in "work".chars() {
            press(&mut m, Char(c));
        }
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        assert!(
            matches!(&m.modal, Some(Modal::Confirm { question, .. }) if question.contains("work")),
            "{:?}",
            m.modal
        );
        assert_eq!(m.screen, Screen::Account, "no login before the answer");
        assert_eq!(press(&mut m, Char('n')), Effect::None);
        assert_eq!((m.modal.is_none(), m.screen), (true, Screen::Account));
        press(&mut m, Char('n'));
        for c in "work".chars() {
            press(&mut m, Char(c));
        }
        press(&mut m, Key::Enter);
        assert_eq!(
            press(&mut m, Char('y')),
            Effect::StartLogin {
                account: Some("work".into()),
                agent: None
            }
        );
        assert_eq!((m.screen, &m.login), (Screen::Login, &Login::Starting));
    }

    #[test]
    fn log_out_asks_first_and_stays_on_account_signed_out() {
        let mut m = on(Screen::Account);
        assert_eq!(press(&mut m, Char('x')), Effect::None);
        assert_eq!(press(&mut m, Char('y')), Effect::Logout("default".into()));
        assert!(matches!(m.identity, Remote::Ready(_)));
        update(&mut m, Msg::Reloaded((*fixture(false).facts).clone()));
        // WHY: the log out dropped the user on Home with no word of it; they
        // asked from Account and read the answer there.
        assert_eq!(m.screen, Screen::Account);
        // WHY: the Account screen reads the plan from the identity, so a
        // stale one would show the account that just left.
        assert_eq!(
            (&m.identity, &m.credits),
            (&Remote::Loading, &Remote::Loading)
        );
        let mut out = fixture(false);
        out.screen = Screen::Account;
        std::rc::Rc::make_mut(&mut out.facts)
            .accounts
            .iter_mut()
            .for_each(|a| a.has_key = false);
        press(&mut out, Char('x'));
        assert_eq!(
            out.modal,
            Some(Modal::Confirm {
                question: "Remove \"default\"? It holds no key.".into(),
                yes: Effect::RemoveAccount("default".into())
            }),
            "no key: nothing to log out of, so x offers to remove the row"
        );
        assert_eq!(
            press(&mut out, Char('y')),
            Effect::RemoveAccount("default".into())
        );
    }

    fn plain(m: &Launcher) -> String {
        let caps = crate::term::Caps::detect(&Default::default(), true, 100, 30);
        view::view(m, &caps, 100, 30).plain()
    }

    /// The fixture with `work` logged out: claude and pi are bound to it.
    fn work_logged_out() -> Launcher {
        let mut m = fixture(true);
        let facts = std::rc::Rc::make_mut(&mut m.facts);
        facts.accounts[1].has_key = false;
        for row in facts.rows.iter_mut().filter(|r| r.account.text() == "work") {
            row.ready = false;
        }
        m
    }

    #[test]
    fn an_agent_bound_to_a_keyless_account_signs_that_account_in_not_the_active_one() {
        // WHY: Home said "launch" because the active account had a key. Enter
        // then left the launcher for the old device login and replaced the
        // key of the account that worked.
        let mut m = work_logged_out();
        let frame = plain(&m);
        assert!(frame.contains("sign in and launch"), "{frame}");
        assert!(!frame.contains("↵ launch"), "{frame}");
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::StartLogin {
                account: Some("work".into()),
                agent: Some(agent("claude"))
            }
        );
        assert!(plain(&m).contains("Sign in · work"));
        // Signed in, but not for claude yet: nothing launches.
        let unchanged = (*m.facts).clone();
        assert_eq!(update(&mut m, Msg::Reloaded(unchanged)), Effect::None);
        assert_eq!(m.resume, Some(agent("claude")));
        let mut ready = (*m.facts).clone();
        ready.rows.iter_mut().for_each(|r| r.ready = true);
        assert_eq!(
            update(&mut m, Msg::Reloaded(ready)),
            Effect::Launch(agent("claude"))
        );
        // WHY: the hint said `login --device`, which signs in the active
        // account, not work.
        assert!(
            plain(&m).contains("$ anyr login --device --profile work"),
            "{}",
            plain(&m)
        );
        // An agent on the account that still has its key launches at once.
        let mut m = work_logged_out();
        press(&mut m, Key::Down);
        assert_eq!(press(&mut m, Key::Enter), Effect::Launch(agent("opencode")));
    }

    #[test]
    fn a_signed_out_active_account_does_not_stop_an_agent_with_its_own_key() {
        // WHY: the active account lost its key, but claude launches with work.
        let mut m = fixture(false);
        let facts = std::rc::Rc::make_mut(&mut m.facts);
        facts
            .rows
            .iter_mut()
            .for_each(|r| r.ready = r.account.text() == "work");
        assert_eq!(press(&mut m, Key::Enter), Effect::Launch(agent("claude")));
    }

    #[test]
    fn adding_an_account_returns_to_account_with_a_notice() {
        // WHY: a finished sign-in dropped the user on Home with no word.
        let mut m = on(Screen::Account);
        press(&mut m, Char('n'));
        for c in "team".chars() {
            press(&mut m, Char(c));
        }
        press(&mut m, Key::Enter);
        assert_eq!(m.screen, Screen::Login);
        update(&mut m, Msg::DeviceDone(Ok("team".into())));
        assert_eq!(m.screen, Screen::Account);
        assert!(
            plain(&m).contains("Signed in to \"team\"."),
            "{}",
            plain(&m)
        );
        // Esc from the login goes back there too.
        let mut m = on(Screen::Account);
        press(&mut m, Char('l'));
        press(&mut m, Char('y'));
        assert_eq!(press(&mut m, Key::Esc), Effect::CancelLogin);
        assert_eq!(m.screen, Screen::Account);
    }

    #[test]
    fn account_signs_in_the_row_under_the_cursor_and_asks_before_replacing_a_key() {
        // WHY: with no key there was no way to sign in from Account but `n`.
        let mut m = work_logged_out();
        m.screen = Screen::Account;
        m.cursor = 1;
        assert!(plain(&m).contains("l sign in"), "{}", plain(&m));
        assert_eq!(
            press(&mut m, Char('l')),
            Effect::StartLogin {
                account: Some("work".into()),
                agent: None
            }
        );
        let mut m = on(Screen::Account);
        assert_eq!(press(&mut m, Char('l')), Effect::None);
        assert!(matches!(
            &m.modal,
            Some(Modal::Confirm { question, .. }) if question.contains("default")
        ));
    }

    #[test]
    fn account_with_no_accounts_at_all_still_signs_in_with_l() {
        // WHY: on a fresh home the Account screen has no row to act on, and
        // offered only `n add`.
        let mut m = fixture(false);
        std::rc::Rc::make_mut(&mut m.facts).accounts.clear();
        m.screen = Screen::Account;
        assert!(plain(&m).contains("l sign in"), "{}", plain(&m));
        assert_eq!(
            press(&mut m, Char('l')),
            Effect::StartLogin {
                account: None,
                agent: None
            }
        );
    }

    #[test]
    fn a_keyless_row_can_be_removed_after_a_yes() {
        let mut m = work_logged_out();
        m.screen = Screen::Account;
        m.cursor = 1;
        assert_eq!(press(&mut m, Char('x')), Effect::None);
        assert_eq!(
            press(&mut m, Char('y')),
            Effect::RemoveAccount("work".into())
        );
        // A row with a key logs out, never removes.
        let mut m = on(Screen::Account);
        press(&mut m, Char('x'));
        assert_eq!(press(&mut m, Char('y')), Effect::Logout("default".into()));
    }

    #[test]
    fn a_broken_config_keeps_the_user_on_settings_and_offers_no_sign_in() {
        // WHY: breaking the YAML in the editor moved the user to Home, which
        // still offered a sign-in that failed with the error printed twice.
        let mut m = on(Screen::Settings);
        let mut broken = (*fixture(false).facts).clone();
        broken.config_error = Some("~/.anyrouter/config.yaml: line 3: bad".into());
        broken.rows.iter_mut().for_each(|r| r.ready = false);
        assert_eq!(update(&mut m, Msg::Reloaded(broken)), Effect::None);
        assert_eq!(m.screen, Screen::Settings);
        let frame = plain(&m);
        assert!(frame.contains("config unreadable · e edit"), "{frame}");
        press(&mut m, Key::Esc);
        assert_eq!(m.screen, Screen::Home);
        assert_eq!(press(&mut m, Char('l')), Effect::None, "no sign-in");
        let frame = plain(&m);
        assert!(!frame.contains("sign in"), "{frame}");
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        assert_eq!(m.screen, Screen::Settings, "enter leads to the fix");
        m.screen = Screen::Account;
        assert_eq!(press(&mut m, Char('n')), Effect::None);
        assert_eq!(m.modal, None, "no add account either");
    }

    #[test]
    fn a_rejected_key_says_so_and_l_signs_in_again() {
        // WHY: a revoked key read "restricted key", and r retried forever.
        let mut m = fixture(true);
        let why = crate::exit::classify(&crate::http::key_rejected_error()).1;
        m.credits = Remote::Failed(why.clone());
        m.identity = Remote::Failed(why);
        let frame = plain(&m);
        assert!(frame.contains("key rejected"), "{frame}");
        assert!(frame.contains("l sign in again"), "{frame}");
        assert_eq!(
            press(&mut m, Char('l')),
            Effect::StartLogin {
                account: None,
                agent: None
            }
        );
        // A key that works keeps l quiet.
        assert_eq!(press(&mut fixture(true), Char('l')), Effect::None);
    }

    #[test]
    fn the_claude_tiers_are_labelled_with_the_account_they_belong_to() {
        // WHY: tiers are stored per account but the group read as shared.
        let m = on(Screen::Agent(agent("claude")));
        let frame = plain(&m);
        assert!(frame.contains("Claude tiers · work"), "{frame}");
        assert!(
            !frame.contains("shared")
                || !frame
                    .lines()
                    .any(|l| l.contains("haiku") && l.contains("shared")),
            "{frame}"
        );
    }

    #[test]
    fn log_out_acts_on_the_account_under_the_cursor_and_o_is_not_log_out() {
        // WHY: o logged out the active account whatever row the cursor named,
        // and o means open on the Settings screen.
        let mut m = on(Screen::Account);
        press(&mut m, Key::Down);
        press(&mut m, Char('x'));
        let Some(Modal::Confirm { question, .. }) = &m.modal else {
            panic!("no question");
        };
        assert!(question.contains("work"), "{question}");
        assert_eq!(press(&mut m, Char('y')), Effect::Logout("work".into()));
        assert_eq!(press(&mut m, Char('o')), Effect::None);
        assert_eq!(m.modal, None, "o does nothing on Account");
    }

    #[test]
    fn a_question_is_answered_yes_only_by_y() {
        // WHY: Enter, the key already under the finger, ran an install or
        // removed a key.
        let mut m = on(Screen::Account);
        for key in [Key::Enter, Key::Esc] {
            press(&mut m, Char('x'));
            assert_eq!(press(&mut m, key), Effect::None, "{key:?}");
            assert_eq!(m.modal, None, "{key:?} cancels");
        }
    }

    #[test]
    fn enter_on_a_missing_agent_asks_before_installing() {
        let mut m = super::frames::expanded(true);
        let missing = super::frames::cursor_on_missing(&mut m);
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        assert!(matches!(m.modal, Some(Modal::Confirm { .. })));
        assert_eq!(press(&mut m, Char('y')), Effect::Install(missing));
        press(&mut m, Key::Enter);
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::None,
            "enter does not install"
        );
        assert_eq!(press(&mut m, Key::Esc), Effect::None);
        assert_eq!(m.modal, None);
        assert_eq!(
            m.screen,
            Screen::Home,
            "esc closes the question, not the launcher"
        );
    }

    #[test]
    fn agent_rows_edit_and_reset_their_own_setting() {
        let mut m = on(Screen::Agent(agent("claude")));
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::PickModel(Some(Setting::Model("claude".into())))
        );
        assert_eq!(
            press(&mut m, Char('x')),
            Effect::None,
            "an inherited model has nothing to reset"
        );
        cursor_on(&mut m, Field::Account);
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::PickAccount(agent("claude"))
        );
        assert_eq!(
            press(&mut m, Char('x')),
            Effect::Set(Setting::Account("claude".into()), None)
        );
        cursor_on(&mut m, Field::Exacto);
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::Set(Setting::Exacto("claude".into()), Some("on".into()))
        );
        cursor_on(&mut m, Field::Tier(Tier::Opus));
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::PickModel(Some(Setting::ClaudeTier(Tier::Opus)))
        );
        cursor_on(&mut m, Field::Args);
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        for c in " -c".chars() {
            press(&mut m, Char(c));
        }
        press(&mut m, Key::Backspace);
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::Set(Setting::Args("claude".into()), Some("--verbose -".into()))
        );
        assert!(
            !m.fields().contains(&Field::Install),
            "claude is installed, so there is nothing to install"
        );
        m.screen = Screen::Agent(agent("pool"));
        cursor_on(&mut m, Field::Install);
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        assert!(matches!(m.modal, Some(Modal::Confirm { .. })));
    }

    #[test]
    fn back_keys_return_home_on_the_row_left() {
        for key in [Key::Esc, Key::Left, Char('q')] {
            for screen in [
                Screen::Agent(agent("pi")),
                Screen::Account,
                Screen::Settings,
            ] {
                let mut m = fixture(true);
                m.home_cursor = 2;
                m.screen = screen;
                assert_eq!(press(&mut m, key), Effect::None);
                assert_eq!(
                    (m.screen, m.cursor),
                    (Screen::Home, 2),
                    "{key:?} on {screen:?}"
                );
            }
        }
    }

    #[test]
    fn account_keys() {
        let mut m = on(Screen::Account);
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::None,
            "already the active account"
        );
        press(&mut m, Key::Down);
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::SwitchAccount("work".into())
        );
        assert_eq!(press(&mut m, Char('r')), Effect::Refresh);
        // WHY: the figures on screen stay until the new answer, so a lookup
        // that fails still leaves the last good ones.
        assert!(matches!(m.identity, Remote::Ready(_)), "{:?}", m.identity);
        m.identity = Remote::Failed("offline".into());
        press(&mut m, Char('r'));
        assert_eq!(m.identity, Remote::Loading);
        assert_eq!(press(&mut m, Char('d')), Effect::OpenDashboard);
    }

    #[test]
    fn settings_keys() {
        let mut m = on(Screen::Settings);
        assert_eq!(press(&mut m, Key::Enter), Effect::PickModel(None));
        assert_eq!(press(&mut m, Char('e')), Effect::EditConfig);
        assert_eq!(press(&mut m, Char('o')), Effect::OpenConfig);
        let at = |m: &mut Launcher, pref: Pref| {
            m.cursor = PREFS.iter().position(|p| *p == pref).unwrap()
        };
        at(&mut m, Pref::AutoUpdate);
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::Set(Setting::UpdateAuto, Some("false".into()))
        );
        assert_eq!(
            press(&mut m, Char('x')),
            Effect::None,
            "not set, nothing to reset"
        );
        at(&mut m, Pref::ConfigFile);
        assert_eq!(press(&mut m, Key::Enter), Effect::EditConfig);
    }

    #[test]
    fn help_lists_keys_arrows_scroll_it_and_any_other_key_closes_it() {
        let mut m = fixture(true);
        press(&mut m, Char('?'));
        assert_eq!(m.modal, Some(Modal::Help { at: 0 }));
        press(&mut m, Key::Down);
        press(&mut m, Char('j'));
        assert_eq!(
            m.modal,
            Some(Modal::Help { at: 2 }),
            "arrows scroll, not close"
        );
        press(&mut m, Key::Up);
        assert_eq!(m.modal, Some(Modal::Help { at: 1 }));
        for _ in 0..100 {
            press(&mut m, Key::Down);
        }
        let Some(Modal::Help { at }) = m.modal else {
            panic!("the overlay closed while scrolling")
        };
        assert_eq!(at, help_len(&m) - 1, "stops at the last key");
        assert_eq!(press(&mut m, Char('q')), Effect::None);
        assert_eq!(m.modal, None);
    }

    #[test]
    fn the_default_agent_row_opens_a_picker_that_reaches_every_installed_agent() {
        // WHY: Enter used to cycle over rows that re-sort around the chosen
        // agent, so the third agent and "last used" could not be reached.
        let mut m = on(Screen::Settings);
        m.cursor = PREFS.iter().position(|p| *p == Pref::Agent).unwrap();
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        let Some(Modal::Pick { options, .. }) = m.modal.clone() else {
            panic!("expected a picker, got {:?}", m.modal)
        };
        let installed: Vec<&str> = m
            .facts
            .rows
            .iter()
            .filter(|r| r.path.is_some())
            .map(|r| r.agent.id)
            .collect();
        assert!(installed.len() >= 3, "the fixture installs three agents");
        assert_eq!(options.len(), installed.len() + 1);
        assert_eq!(options[0], None, "last used comes first");
        let mut reached = Vec::new();
        for (i, option) in options.iter().enumerate() {
            let mut p = m.clone();
            for _ in 0..i {
                press(&mut p, Key::Down);
            }
            let effect = press(&mut p, Key::Enter);
            assert_eq!(effect, Effect::Set(Setting::DefaultAgent, option.clone()));
            reached.push(option.clone());
        }
        for id in installed {
            assert!(reached.contains(&Some(id.to_string())), "{id}");
        }
        assert_eq!(press(&mut m, Key::Esc), Effect::None);
        assert_eq!(m.modal, None, "Esc leaves without a change");
    }

    #[test]
    fn the_update_channel_asks_before_it_changes() {
        // WHY: one stray Enter must not move updates to the beta channel.
        let mut m = on(Screen::Settings);
        m.cursor = PREFS.iter().position(|p| *p == Pref::Channel).unwrap();
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        let Some(Modal::Confirm { question, .. }) = m.modal.clone() else {
            panic!("expected a question, got {:?}", m.modal)
        };
        assert!(
            question.contains("stable") && question.contains("beta"),
            "{question}"
        );
        assert_eq!(
            press(&mut m.clone(), Key::Enter),
            Effect::None,
            "Enter is not yes"
        );
        assert_eq!(
            press(&mut m, Char('y')),
            Effect::Set(Setting::UpdateChannel, Some("beta".into()))
        );
        let bindings: Vec<&str> = {
            let m = &m;
            bindings(m).filter(|b| b.acts(m)).map(|b| b.label).collect()
        };
        assert!(bindings.contains(&"edit"), "{bindings:?}");
    }

    fn all_states() -> Vec<Launcher> {
        let mut states = Vec::new();
        let mut pinned = fixture(true);
        std::rc::Rc::make_mut(&mut pinned.facts).channel = Some("beta".into());
        let mut broken = fixture(false);
        std::rc::Rc::make_mut(&mut broken.facts).config_error = Some("config.yaml: line 1".into());
        let mut rejected = fixture(true);
        rejected.credits = Remote::Failed(crate::http::KEY_REJECTED.into());
        let mut bare = fixture(false);
        std::rc::Rc::make_mut(&mut bare.facts).accounts.clear();
        let mut keyless = fixture(true);
        std::rc::Rc::make_mut(&mut keyless.facts).accounts[1].has_key = false;
        std::rc::Rc::make_mut(&mut keyless.facts)
            .rows
            .iter_mut()
            .for_each(|r| r.ready = false);
        let mut staged = fixture(true);
        staged.update = Update::Ready {
            version: "0.1.47".into(),
        };
        for base in [
            fixture(true),
            fixture(false),
            staged,
            pinned,
            super::frames::expanded(true),
            broken,
            rejected,
            keyless,
            bare,
        ] {
            let mut screens = vec![
                Screen::Home,
                Screen::Account,
                Screen::Settings,
                Screen::Login,
            ];
            screens.extend(AGENTS.iter().map(Screen::Agent));
            for screen in screens {
                let mut m = base.clone();
                m.screen = screen;
                m.login = Login::Failed("refused".into());
                for cursor in 0..m.len().max(1) {
                    m.cursor = cursor;
                    states.push(m.clone());
                }
            }
        }
        states
    }

    #[test]
    fn no_two_bindings_on_one_key_act_in_the_same_state() {
        // WHY: `on_key` runs the first binding that acts, and the footer gives
        // one key one place; neither is right if two could both act.
        for m in all_states() {
            for b in bindings(&m).filter(|b| b.acts(&m)) {
                for key in b.keys {
                    let acting = bindings(&m)
                        .filter(|o| o.keys.contains(key) && o.acts(&m))
                        .count();
                    assert_eq!(acting, 1, "{key:?} on {:?} at {}", m.screen, m.cursor);
                }
            }
        }
    }

    #[test]
    fn every_binding_acts_in_some_state() {
        // WHY: the footer and the overlay read KEYS; a binding that never acts
        // would advertise a dead key.
        let states = all_states();
        for b in KEYS {
            assert!(
                states
                    .iter()
                    .filter(|m| b.screen == ScreenKind::Any || m.screen.kind() == b.screen)
                    .any(|m| b.acts(m)),
                "{:?} {} {} never acts",
                b.screen,
                b.glyph,
                b.label
            );
        }
    }

    #[test]
    fn each_agent_row_writes_the_setting_its_command_line_names() {
        // WHY: a launcher row and the config set line under it must write the
        // same thing, or the printed command teaches the wrong key.
        let caps = crate::term::Caps::detect(&Default::default(), true, 120, 40);
        for a in AGENTS {
            let mut m = on(Screen::Agent(a));
            for (i, field) in m.fields().into_iter().enumerate() {
                m.cursor = i;
                let frame = view::view(&m, &caps, 120, 40).plain();
                let command = frame.lines().last().unwrap().to_string();
                let Some(setting) = field.setting(a) else {
                    assert!(command.contains("agents install"), "{command}");
                    continue;
                };
                let key = command.split_whitespace().nth(4).unwrap();
                assert_eq!(settings::parse_key(key), Ok(setting.clone()), "{command}");
                let mut edited = m.clone();
                let carried = match edit_field(&mut edited) {
                    Effect::Set(s, _) | Effect::PickModel(Some(s)) => Some(s),
                    Effect::PickAccount(agent) => Some(Setting::Account(agent.id.into())),
                    Effect::None => match edited.modal {
                        Some(Modal::Input {
                            field: InputField::Args(agent),
                            ..
                        }) => Some(Setting::Args(agent.id.into())),
                        _ => None,
                    },
                    _ => None,
                };
                assert_eq!(carried, Some(setting), "{} {field:?}", a.id);
            }
        }
    }

    #[test]
    fn rows_list_installed_agents_first_and_the_preferred_one_on_top() {
        let ids: Vec<&str> = fixture(true)
            .facts
            .rows
            .iter()
            .map(|r| r.agent.id)
            .collect();
        assert_eq!(&ids[..5], ["claude", "opencode", "pi", "fx", "grok"]);
        assert_eq!(ids.len(), AGENTS.len());
        let cfg = super::frames::fixture_config();
        let seen = Seen {
            key: None,
            base_url: String::new(),
            config_path: String::new(),
            bin: "anyr".into(),
            preferred: Some("grok".into()),
            config_error: None,
            update_off_by: None,
            identities: Default::default(),
            ready: Vec::new(),
        };
        let facts = Facts::gather(&cfg, seen, &|a| {
            (a.id != "claude").then(|| a.bin.to_string())
        });
        assert_eq!(facts.rows[0].agent.id, "grok");
        assert_eq!(facts.rows.last().unwrap().agent.id, "claude");
        assert!(!facts.signed_in);
    }

    #[test]
    fn home_names_a_config_it_cannot_read() {
        // WHY: "not signed in" on its own sends the user to sign in over a
        // file that still holds their keys.
        let mut facts = (*fixture(false).facts).clone();
        facts.config_error =
            Some("~/.anyrouter/config.yaml: line 4: \"profiles\" must be a map".into());
        let m = Launcher::new(facts.clone(), Screen::Home);
        for (cols, rows) in [(120, 30), (60, 12)] {
            let caps = crate::term::Caps::detect(&Default::default(), true, cols, rows);
            let frame = view::view(&m, &caps, cols, rows).plain();
            assert!(frame.contains("config.yaml: line 4"), "{frame}");
        }
        assert!(view::listing(&facts).contains("config.yaml: line 4"));
    }

    #[test]
    fn screen_names_for_the_dump() {
        assert_eq!(Screen::named("settings"), Some(Screen::Settings));
        assert_eq!(
            Screen::named("agent:cc"),
            Some(Screen::Agent(agent("claude")))
        );
        assert_eq!(
            Screen::named("agent:codex"),
            Some(Screen::Agent(agent("codex")))
        );
    }
}
