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

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Screen {
    Home,
    Agent(&'static Agent),
    Account,
    Settings,
    Login,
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
    Help,
    Confirm { question: String, yes: Effect },
    Input { field: InputField, text: String },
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
    Failed(String),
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
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentRow {
    pub agent: &'static Agent,
    /// Where the binary is; None when the agent is not installed.
    pub path: Option<String>,
    pub model: Value,
    pub account: Value,
    pub args: Value,
    pub yolo: Value,
    pub exacto: bool,
    pub tools: bool,
    pub context_1m: bool,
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
    /// Why the config file cannot be used, when it cannot. Nothing is written
    /// until it parses again.
    pub config_error: Option<String>,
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
            .map(|agent| agent_row(cfg, agent, installed(agent), &default_model))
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
            accounts: cfg
                .profiles
                .iter()
                .map(|(name, p)| AccountRow {
                    name: name.clone(),
                    key_masked: crate::key::mask_api_key(p.api_key.as_deref()),
                })
                .collect(),
            default_model,
            default_agent: settings::get(cfg, &Setting::DefaultAgent),
            last_agent: cfg.last_tool.clone(),
            rows,
            auto_update: cfg.auto_update,
            channel: cfg.channel.clone(),
            mcp_auto: cfg.mcp_auto,
            config_error: seen.config_error,
        }
    }

    pub fn row(&self, agent: &Agent) -> Option<&AgentRow> {
        self.rows.iter().find(|r| r.agent == agent)
    }
}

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
        .get(&cfg.active_profile)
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
    AgentRow {
        agent,
        path,
        model: own(
            nonempty(binding.and_then(|b| b.default_model.as_deref()))
                .map(|m| crate::spawn::display_model_id(&m)),
            default_model,
        ),
        account: own(
            nonempty(binding.and_then(|b| b.profile.as_deref())),
            &cfg.active_profile,
        ),
        args: own(settings::get(cfg, &Setting::Args(id.clone())), "none"),
        yolo: own(
            settings::get(cfg, &Setting::Yolo(id.clone())).map(|v| on_off(v == "true").into()),
            "off",
        ),
        exacto: on(Setting::Exacto(id.clone())),
        tools: on(Setting::Tools(id.clone())),
        context_1m: on(Setting::Context1m(id)),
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
    pub fn for_agent(agent: &Agent) -> Vec<Field> {
        let mut fields = vec![
            Field::Model,
            Field::Account,
            Field::Args,
            Field::Yolo,
            Field::Exacto,
            Field::Tools,
            Field::Context1m,
        ];
        if agent.id == "claude" {
            fields.extend([Tier::Haiku, Tier::Sonnet, Tier::Opus, Tier::Fable].map(Field::Tier));
        }
        fields.push(Field::Install);
        fields
    }

    /// The setting this row writes; None for the install row.
    pub fn setting(self, agent: &Agent) -> Option<Setting> {
        let id = agent.id.to_string();
        Some(match self {
            Field::Model => Setting::Model(id),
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
    Notice(String),
    /// Unix seconds, for the login countdown.
    Tick(u64),
    DeviceStarted(Device),
    /// The account a login saved, or why it failed.
    DeviceDone(Result<String, String>),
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
    Refresh,
    EditConfig,
    OpenConfig,
    OpenDashboard,
}

impl Effect {
    /// Effects that print, prompt or hand the terminal to another program.
    pub fn needs_terminal(&self) -> bool {
        matches!(
            self,
            Effect::Launch(_)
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
    /// The agent to launch once sign-in succeeds.
    pub resume: Option<&'static Agent>,
    /// The account the login in progress is for; None is the active one.
    pub login_for: Option<String>,
    /// Where the login screen is.
    pub login: Login,
    pub notice: Option<String>,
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
            resume: None,
            login_for: None,
            login: Login::Starting,
            notice: None,
            now: 0,
        }
    }

    pub fn len(&self) -> usize {
        match self.screen {
            Screen::Home => self.facts.rows.len(),
            Screen::Agent(agent) => Field::for_agent(agent).len(),
            Screen::Account => self.facts.accounts.len(),
            Screen::Settings => PREFS.len(),
            Screen::Login => 0,
        }
    }

    fn row(&self) -> Option<&AgentRow> {
        match self.screen {
            Screen::Home => self.facts.rows.get(self.cursor),
            Screen::Agent(agent) => self.facts.row(agent),
            _ => None,
        }
    }

    pub fn field(&self) -> Option<Field> {
        match self.screen {
            Screen::Agent(agent) => Field::for_agent(agent).get(self.cursor).copied(),
            _ => None,
        }
    }

    pub fn pref(&self) -> Option<Pref> {
        match self.screen {
            Screen::Settings => PREFS.get(self.cursor).copied(),
            _ => None,
        }
    }

    fn go(&mut self, screen: Screen) -> Option<Effect> {
        if self.screen == Screen::Home {
            self.home_cursor = self.cursor;
        }
        self.cursor = if screen == Screen::Home {
            self.home_cursor
        } else {
            0
        };
        self.screen = screen;
        Some(Effect::None)
    }

    fn sign_in(&mut self, account: Option<String>) -> Option<Effect> {
        self.go(Screen::Login);
        self.login = Login::Starting;
        self.login_for = account.clone();
        Some(Effect::StartLogin {
            account,
            agent: self.resume,
        })
    }

    fn ask(&mut self, question: String, yes: Effect) -> Option<Effect> {
        self.modal = Some(Modal::Confirm { question, yes });
        Some(Effect::None)
    }

    fn refresh(&mut self) -> Effect {
        self.identity = Remote::Loading;
        self.credits = Remote::Loading;
        Effect::Refresh
    }

    fn clamp(&mut self) {
        self.cursor = self.cursor.min(self.len().saturating_sub(1));
    }
}

pub type Act = fn(&mut Launcher) -> Option<Effect>;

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

/// One key on one screen. `act` returns None when the key does nothing
/// in this state, so the footer, which shows only keys that act, cannot name a
/// dead key.
pub struct Binding {
    pub screen: ScreenKind,
    pub keys: &'static [Key],
    pub glyph: &'static str,
    pub label: &'static str,
    pub show: Show,
    /// Acts on the cursor row; the line driver takes it as `<key><n>`.
    pub row: bool,
    pub act: Act,
}

impl Binding {
    /// Whether this key does anything in `m`, without changing `m`.
    pub fn acts(&self, m: &Launcher) -> bool {
        (self.act)(&mut m.clone()).is_some()
    }
}

const fn bind(
    screen: ScreenKind,
    keys: &'static [Key],
    glyph: &'static str,
    label: &'static str,
    show: Show,
    row: bool,
    act: Act,
) -> Binding {
    Binding {
        screen,
        keys,
        glyph,
        label,
        show,
        row,
        act,
    }
}

const ENTER: &[Key] = &[Key::Enter];
const BACK: &[Key] = &[Key::Esc, Key::Left, Key::Char('q')];

fn installed(m: &Launcher) -> Option<&'static Agent> {
    m.row().filter(|r| r.path.is_some()).map(|r| r.agent)
}

fn missing(m: &Launcher) -> Option<&'static Agent> {
    m.row().filter(|r| r.path.is_none()).map(|r| r.agent)
}

fn offer_install(m: &mut Launcher, agent: &'static Agent) -> Option<Effect> {
    m.ask(
        format!("Install {}? This runs: {}", agent.name, agent.install),
        Effect::Install(agent),
    )
}

fn edit_field(m: &mut Launcher) -> Option<Effect> {
    let Screen::Agent(agent) = m.screen else {
        return None;
    };
    let row = m.facts.row(agent)?.clone();
    let field = m.field()?;
    let flip = |on: bool| Effect::Set(field.setting(agent).unwrap(), Some(on_off(!on).into()));
    Some(match field {
        Field::Model | Field::Tier(_) => Effect::PickModel(field.setting(agent)),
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
        Field::Install if row.path.is_none() => return offer_install(m, agent),
        Field::Install => return None,
    })
}

fn reset_field(m: &mut Launcher) -> Option<Effect> {
    let Screen::Agent(agent) = m.screen else {
        return None;
    };
    let row = m.facts.row(agent)?;
    let field = m.field()?;
    let set = match field {
        Field::Model => row.model.is_own(),
        Field::Account => row.account.is_own(),
        Field::Args => row.args.is_own(),
        Field::Yolo => row.yolo.is_own(),
        Field::Exacto => row.exacto,
        Field::Tools => row.tools,
        Field::Context1m => row.context_1m,
        Field::Tier(t) => row.tiers.iter().any(|(x, v)| *x == t && v.is_own()),
        Field::Install => false,
    };
    set.then(|| Effect::Set(field.setting(agent).unwrap(), None))
}

fn edit_pref(m: &mut Launcher) -> Option<Effect> {
    let f = &m.facts;
    Some(match m.pref()? {
        Pref::Model => Effect::PickModel(None),
        Pref::Agent => {
            let mut choices: Vec<Option<String>> = vec![None];
            choices.extend(
                f.rows
                    .iter()
                    .filter(|r| r.path.is_some())
                    .map(|r| Some(r.agent.id.to_string())),
            );
            let at = choices
                .iter()
                .position(|c| *c == f.default_agent)
                .unwrap_or(0);
            Effect::Set(
                Setting::DefaultAgent,
                choices[(at + 1) % choices.len()].clone(),
            )
        }
        Pref::AutoUpdate => Effect::Set(
            Setting::UpdateAuto,
            Some((!f.auto_update.unwrap_or(true)).to_string()),
        ),
        Pref::Channel => {
            let next = if f.channel.as_deref() == Some("beta") {
                "stable"
            } else {
                "beta"
            };
            Effect::Set(Setting::UpdateChannel, Some(next.into()))
        }
        Pref::Mcp => {
            let next = match f.mcp_auto {
                None => Some("true".to_string()),
                Some(true) => Some("false".to_string()),
                Some(false) => None,
            };
            Effect::Set(Setting::McpAuto, next)
        }
        Pref::ConfigFile => Effect::EditConfig,
    })
}

fn reset_pref(m: &mut Launcher) -> Option<Effect> {
    let f = &m.facts;
    let set = match m.pref()? {
        Pref::Agent => f.default_agent.is_some(),
        Pref::AutoUpdate => f.auto_update.is_some(),
        Pref::Channel => f.channel.is_some(),
        Pref::Mcp => f.mcp_auto.is_some(),
        Pref::Model | Pref::ConfigFile => false,
    };
    let setting = m.pref()?.setting()?;
    set.then_some(Effect::Set(setting, None))
}

fn move_by(m: &mut Launcher, up: bool) -> Option<Effect> {
    let last = m.len().saturating_sub(1);
    m.cursor = if up {
        m.cursor.saturating_sub(1)
    } else {
        (m.cursor + 1).min(last)
    };
    Some(Effect::None)
}

use Key::{Char, Ctrl};
use ScreenKind as S;

/// Every key the launcher answers, by screen. `update`, the footer and the
/// `?` overlay all read this one table.
pub static KEYS: &[Binding] = &[
    bind(S::Home, ENTER, "↵", "launch", Show::Always, true, |m| {
        let agent = installed(m).filter(|_| m.facts.signed_in)?;
        Some(Effect::Launch(agent))
    }),
    bind(
        S::Home,
        ENTER,
        "↵",
        "sign in and launch",
        Show::Always,
        true,
        |m| {
            let agent = installed(m).filter(|_| !m.facts.signed_in)?;
            m.resume = Some(agent);
            m.sign_in(None)
        },
    ),
    bind(S::Home, ENTER, "↵", "install", Show::Always, true, |m| {
        let agent = missing(m)?;
        offer_install(m, agent)
    }),
    bind(
        S::Home,
        &[Char('l')],
        "l",
        "sign in",
        Show::Always,
        false,
        |m| {
            if m.facts.signed_in {
                return None;
            }
            m.sign_in(None)
        },
    ),
    bind(
        S::Home,
        &[Char('m')],
        "m",
        "model",
        Show::Always,
        true,
        |m| {
            let agent = m.row()?.agent;
            Some(Effect::PickModel(Some(Setting::Model(agent.id.into()))))
        },
    ),
    bind(
        S::Home,
        &[Char('c'), Key::Right],
        "c",
        "configure",
        Show::Full,
        true,
        |m| {
            let agent = m.row()?.agent;
            m.go(Screen::Agent(agent))
        },
    ),
    bind(
        S::Home,
        &[Char('a')],
        "a",
        "account",
        Show::Full,
        false,
        |m| m.go(Screen::Account),
    ),
    bind(
        S::Home,
        &[Char('s')],
        "s",
        "settings",
        Show::Full,
        false,
        |m| m.go(Screen::Settings),
    ),
    bind(S::Agent, ENTER, "↵", "edit", Show::Always, true, edit_field),
    bind(
        S::Agent,
        &[Char('x')],
        "x",
        "reset",
        Show::Always,
        true,
        reset_field,
    ),
    bind(
        S::Account,
        ENTER,
        "↵",
        "switch",
        Show::Always,
        true,
        |m| {
            let row = m.facts.accounts.get(m.cursor)?;
            (row.name != m.facts.active).then(|| Effect::SwitchAccount(row.name.clone()))
        },
    ),
    bind(
        S::Account,
        &[Char('n')],
        "n",
        "add account",
        Show::Full,
        false,
        |m| {
            m.modal = Some(Modal::Input {
                field: InputField::AccountName,
                text: String::new(),
            });
            Some(Effect::None)
        },
    ),
    bind(
        S::Account,
        &[Char('o')],
        "o",
        "log out",
        Show::Always,
        false,
        |m| {
            if !m.facts.signed_in {
                return None;
            }
            let active = m.facts.active.clone();
            m.ask(
                format!("Log out of {active}? Its key is removed from this machine."),
                Effect::Logout(active),
            )
        },
    ),
    bind(
        S::Account,
        &[Char('r')],
        "r",
        "refresh",
        Show::Full,
        false,
        |m| m.facts.signed_in.then(|| m.refresh()),
    ),
    bind(
        S::Account,
        &[Char('d')],
        "d",
        "dashboard",
        Show::Full,
        false,
        |_| Some(Effect::OpenDashboard),
    ),
    bind(
        S::Settings,
        ENTER,
        "↵",
        "edit",
        Show::Always,
        true,
        edit_pref,
    ),
    bind(
        S::Settings,
        &[Char('x')],
        "x",
        "reset",
        Show::Full,
        true,
        reset_pref,
    ),
    bind(
        S::Settings,
        &[Char('e')],
        "e",
        "editor",
        Show::Always,
        false,
        |_| Some(Effect::EditConfig),
    ),
    bind(
        S::Settings,
        &[Char('o')],
        "o",
        "open",
        Show::Always,
        false,
        |_| Some(Effect::OpenConfig),
    ),
    bind(
        S::Login,
        ENTER,
        "↵",
        "try again",
        Show::Always,
        false,
        |m| {
            if !matches!(m.login, Login::Failed(_)) {
                return None;
            }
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
        |m| {
            m.modal = Some(Modal::Input {
                field: InputField::Key,
                text: String::new(),
            });
            Some(Effect::None)
        },
    ),
    bind(S::Login, BACK, "esc", "cancel", Show::Always, false, |m| {
        m.resume = None;
        m.go(Screen::Home);
        Some(Effect::CancelLogin)
    }),
    bind(S::Agent, BACK, "esc", "back", Show::Always, false, |m| {
        m.go(Screen::Home)
    }),
    bind(S::Account, BACK, "esc", "back", Show::Always, false, |m| {
        m.go(Screen::Home)
    }),
    bind(S::Settings, BACK, "esc", "back", Show::Always, false, |m| {
        m.go(Screen::Home)
    }),
    bind(
        S::Any,
        &[Key::Up, Char('k'), Ctrl('p')],
        "↑↓",
        "move",
        Show::Help,
        false,
        |m| move_by(m, true),
    ),
    bind(
        S::Any,
        &[Key::Down, Char('j'), Ctrl('n')],
        "↑↓",
        "move",
        Show::Help,
        false,
        |m| move_by(m, false),
    ),
    bind(
        S::Any,
        &[Char('?')],
        "?",
        "keys",
        Show::Always,
        false,
        |m| {
            m.modal = Some(Modal::Help);
            Some(Effect::None)
        },
    ),
    bind(
        S::Home,
        &[Char('q'), Key::Esc],
        "q",
        "quit",
        Show::Always,
        false,
        |_| Some(Effect::Quit),
    ),
    bind(
        S::Any,
        &[Ctrl('c'), Ctrl('d')],
        "ctrl-c",
        "quit",
        Show::Help,
        false,
        |_| Some(Effect::Quit),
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
            m.notice = None;
            on_key(m, key)
        }
        Msg::Reloaded(facts) => {
            let was = m.facts.signed_in;
            m.facts = std::rc::Rc::new(facts);
            m.clamp();
            if !m.facts.signed_in {
                if was {
                    m.go(Screen::Home);
                    // Nothing of the account that left stays on screen.
                    m.identity = Remote::Loading;
                    m.credits = Remote::Loading;
                }
                if m.screen != Screen::Login {
                    m.resume = None;
                }
                return Effect::None;
            }
            if let Some(agent) = m.resume.take() {
                return Effect::Launch(agent);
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
        Msg::Notice(text) => {
            m.notice = Some(text);
            Effect::None
        }
        Msg::Tick(now) => {
            m.now = now;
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
                    Ok(_) => {
                        m.go(Screen::Home);
                    }
                    Err(err) => m.login = Login::Failed(err),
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
    for b in bindings(m).filter(|b| b.keys.contains(&key)) {
        if let Some(effect) = (b.act)(m) {
            return effect;
        }
    }
    Effect::None
}

fn on_modal(m: &mut Launcher, modal: Modal, key: Key) -> Effect {
    match (modal, key) {
        (_, Ctrl('c' | 'd')) => Effect::Quit,
        (Modal::Help, _) => Effect::None,
        (Modal::Confirm { yes, .. }, Key::Enter | Char('y' | 'Y')) => match yes {
            // The question came before the login screen, so open it now.
            Effect::StartLogin { account, .. } => m.sign_in(account).unwrap_or(Effect::None),
            yes => yes,
        },
        (Modal::Confirm { .. }, Key::Esc | Char('n' | 'N' | 'q')) => Effect::None,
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
                    m.ask(question, yes).unwrap_or(Effect::None)
                } else if crate::config::valid_account_name(&name) {
                    m.sign_in(Some(name)).unwrap_or(Effect::None)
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

/// Runs effects and reports what changed. `cmd::menu` is the real one.
pub trait Host {
    fn run(&mut self, effect: Effect) -> Result<Flow, String>;
    /// Reports that arrived since the last call, such as credits.
    fn poll(&mut self) -> Vec<Msg>;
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
                if effect.needs_terminal() {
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
        let Screen::Agent(a) = m.screen else { panic!() };
        m.cursor = Field::for_agent(a)
            .iter()
            .position(|f| *f == field)
            .unwrap();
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
        for key in [Char('q'), Key::Esc, Ctrl('c'), Ctrl('d')] {
            assert_eq!(press(&mut fixture(true), key), Effect::Quit, "{key:?}");
        }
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
                account: None,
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
    fn log_out_asks_first_and_returns_home_signed_out() {
        let mut m = on(Screen::Account);
        assert_eq!(press(&mut m, Char('o')), Effect::None);
        assert_eq!(press(&mut m, Char('y')), Effect::Logout("default".into()));
        assert!(matches!(m.identity, Remote::Ready(_)));
        update(&mut m, Msg::Reloaded((*fixture(false).facts).clone()));
        assert_eq!(m.screen, Screen::Home);
        // WHY: the Account screen reads the plan from the identity, so a
        // stale one would show the account that just left.
        assert_eq!(
            (&m.identity, &m.credits),
            (&Remote::Loading, &Remote::Loading)
        );
        let mut out = fixture(false);
        out.screen = Screen::Account;
        press(&mut out, Char('o'));
        assert_eq!(out.modal, None, "signed out: nothing to log out of");
    }

    #[test]
    fn enter_on_a_missing_agent_asks_before_installing() {
        let mut m = fixture(true);
        m.cursor = m.facts.rows.iter().position(|r| r.path.is_none()).unwrap();
        let missing = m.facts.rows[m.cursor].agent;
        assert_eq!(press(&mut m, Key::Enter), Effect::None);
        assert!(matches!(m.modal, Some(Modal::Confirm { .. })));
        assert_eq!(press(&mut m, Char('y')), Effect::Install(missing));
        press(&mut m, Key::Enter);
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
        cursor_on(&mut m, Field::Install);
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::None,
            "claude is installed"
        );
        assert_eq!(m.modal, None);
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
        at(&mut m, Pref::Agent);
        assert_eq!(
            press(&mut m, Key::Enter),
            Effect::Set(Setting::DefaultAgent, Some("claude".into()))
        );
        at(&mut m, Pref::ConfigFile);
        assert_eq!(press(&mut m, Key::Enter), Effect::EditConfig);
    }

    #[test]
    fn help_lists_keys_and_any_key_closes_it() {
        let mut m = fixture(true);
        press(&mut m, Char('?'));
        assert_eq!(m.modal, Some(Modal::Help));
        assert_eq!(press(&mut m, Char('q')), Effect::None);
        assert_eq!(m.modal, None);
    }

    #[test]
    fn every_binding_acts_in_some_state() {
        // WHY: the footer and the overlay read KEYS; a binding that never acts
        // would advertise a dead key.
        let mut states = Vec::new();
        let mut pinned = fixture(true);
        std::rc::Rc::make_mut(&mut pinned.facts).channel = Some("beta".into());
        for base in [fixture(true), fixture(false), pinned] {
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
            for (i, field) in Field::for_agent(a).into_iter().enumerate() {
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
                let carried = match edit_field(&mut edited).unwrap() {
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
        assert_eq!(Screen::named("agent:codex"), None);
    }
}
