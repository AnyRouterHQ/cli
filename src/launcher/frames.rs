//! Golden frames: every screen at five widths in both glyph sets, compared
//! with the files in `src/launcher/frames/`. `ANYR_BLESS=1` rewrites them.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::view::{view, Frame};
use super::{Device, Facts, Key, Launcher, Login, Msg, Remote, Screen, Seen, Update};
use crate::cmd::settings::{self, Setting};
use crate::config::{Config, Profile};
use crate::http::MeInfo;
use crate::term::{text_width, Caps};

pub(crate) const KEY: &str = "sk-ar-v1-testkey-abcdef0123456789";
const WORK_KEY: &str = "sk-ar-v1-workkey-abcdef0123453210";
const INSTALLED: [&str; 5] = ["claude", "opencode", "pi", "fx", "grok"];

pub(crate) fn fixture_config() -> Config {
    let mut cfg = Config {
        active_profile: "default".into(),
        ..Config::default()
    };
    for (name, key) in [("default", KEY), ("work", WORK_KEY)] {
        let profile = Profile {
            api_key: Some(key.into()),
            ..Profile::default()
        };
        cfg.profiles.insert(name.into(), profile);
    }
    let set =
        |cfg: &mut Config, s: Setting, v: &str| settings::set(cfg, &s.key(), &s, Some(v)).unwrap();
    set(
        &mut cfg,
        Setting::Model("pi".into()),
        "deepseek/deepseek-v4-flash",
    );
    set(&mut cfg, Setting::Account("pi".into()), "work");
    set(&mut cfg, Setting::Model("grok".into()), "anyrouter/free");
    set(&mut cfg, Setting::Exacto("grok".into()), "true");
    set(&mut cfg, Setting::Account("claude".into()), "work");
    set(&mut cfg, Setting::Args("claude".into()), "--verbose");
    cfg
}

pub(crate) fn fixture_facts(cfg: &Config, signed_in: bool) -> Facts {
    facts_with(cfg, signed_in, &[])
}

/// The fixture facts with `more` agents installed as well.
pub(crate) fn facts_with(cfg: &Config, signed_in: bool, more: &[&str]) -> Facts {
    let seen = Seen {
        key: signed_in.then(|| KEY.to_string()),
        base_url: "https://anyrouter.dev/api".into(),
        config_path: "~/.anyrouter/config.yaml".into(),
        bin: "anyr".into(),
        preferred: Some("claude".into()),
        config_error: None,
        update_off_by: None,
        identities: Default::default(),
        ready: if signed_in {
            crate::agents::IDS.to_vec()
        } else {
            Vec::new()
        },
    };
    let installed = |a: &'static crate::agents::Agent| {
        (INSTALLED.contains(&a.id) || more.contains(&a.id))
            .then(|| format!("~/.local/bin/{}", a.bin))
    };
    Facts {
        version: "0.1.46".into(),
        ..Facts::gather(cfg, seen, &installed)
    }
}

/// User duyet, $133.83, accounts default and work, five agents installed.
pub(crate) fn fixture(signed_in: bool) -> Launcher {
    let mut m = Launcher::new(fixture_facts(&fixture_config(), signed_in), Screen::Home);
    if signed_in {
        m.identity = Remote::Ready(MeInfo {
            email: Some("me@example.com".into()),
            name: Some("Duyet".into()),
            username: Some("duyet".into()),
            balance: Some(133.83),
            plan: Some("Pro".into()),
        });
        m.credits = Remote::Ready("$133.83".into());
        m.today = Some("$0.86".into());
    }
    m
}

/// The fixture with the agents that are not installed listed as well.
pub(crate) fn expanded(signed_in: bool) -> Launcher {
    let mut m = fixture(signed_in);
    std::rc::Rc::make_mut(&mut m.facts).show_uninstalled = true;
    m
}

/// Put the cursor on the first agent that is not installed, and name it.
pub(crate) fn cursor_on_missing(m: &mut Launcher) -> &'static crate::agents::Agent {
    let rows = m.facts.home_rows();
    let (i, agent) = rows
        .iter()
        .enumerate()
        .find_map(|(i, r)| match r {
            super::HomeRow::Agent(a) if m.facts.row(a).is_some_and(|r| r.path.is_none()) => {
                Some((i, *a))
            }
            _ => None,
        })
        .expect("a missing agent in sight");
    m.cursor = i;
    agent
}

const SIZES: [(usize, usize); 5] = [(28, 12), (40, 14), (60, 20), (80, 24), (120, 30)];

fn caps(ascii: bool, dumb: bool, cols: usize, rows: usize) -> Caps {
    let mut env = BTreeMap::new();
    if ascii {
        env.insert("ANYR_ASCII".to_string(), "1".to_string());
    }
    if dumb {
        env.insert("TERM".to_string(), "dumb".to_string());
    }
    Caps::detect(&env, true, cols, rows)
}

/// Checks every frame must pass, then compares with the golden file.
pub(crate) fn golden(name: &str, frame: &Frame, cols: usize, ascii: bool) {
    let text = frame.plain();
    for line in text.lines() {
        assert!(
            text_width(line) <= cols,
            "{name}: wider than {cols}: {line:?}"
        );
    }
    if ascii {
        assert!(
            text.is_ascii(),
            "{name}: a byte above 0x7F in an ASCII frame:\n{text}"
        );
    }
    // WHY: a frame is what the user's screen shares and records.
    assert!(
        !text.contains(KEY) && !text.contains(WORK_KEY),
        "{name}: full key:\n{text}"
    );
    assert!(!text.contains("rk_"), "{name}: relay token:\n{text}");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("src/launcher/frames")
        .join(format!("{name}.txt"));
    if std::env::var("ANYR_BLESS").is_ok_and(|v| v == "1") {
        std::fs::write(&path, &text).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        text == want,
        "{name} differs from {}; rerun with ANYR_BLESS=1 if the change is intended.\n--- got ---\n{text}--- want ---\n{want}",
        path.display()
    );
}

fn screens() -> Vec<(&'static str, Launcher)> {
    let on = fixture(true);
    let at = |screen: Screen| {
        let mut m = on.clone();
        m.screen = screen;
        m
    };
    vec![
        ("home", on.clone()),
        ("home-signed-out", fixture(false)),
        ("home-expanded", expanded(true)),
        (
            "agent",
            at(Screen::Agent(crate::agents::agent("claude").unwrap())),
        ),
        ("account", at(Screen::Account)),
        ("settings", at(Screen::Settings)),
        ("login", {
            let mut m = fixture(false);
            m.screen = Screen::Login;
            m.login = Login::Waiting(Device {
                uri: "https://anyrouter.dev/cli/device?code=ABCD-EFGH".into(),
                code: "ABCD-EFGH".into(),
                opened: true,
                expires_at: 1_000_581,
            });
            m.now = 1_000_000;
            m
        }),
    ]
}

#[test]
fn every_screen_matches_its_golden_frame_at_every_width() {
    for (name, m) in screens() {
        for (cols, rows) in SIZES {
            for ascii in [false, true] {
                let set = if ascii { "ascii" } else { "unicode" };
                let frame = view(&m, &caps(ascii, false, cols, rows), cols, rows);
                golden(&format!("{name}-{cols}-{set}"), &frame, cols, ascii);
            }
        }
        let frame = view(&m, &caps(false, true, 80, 24), 80, 24);
        golden(&format!("{name}-line"), &frame, 80, true);
    }
}

/// The fixture with its two lookups in one state.
fn header_state(name: &str) -> Launcher {
    let mut m = fixture(true);
    let me = match &m.identity {
        Remote::Ready(me) => me.clone(),
        _ => unreachable!("the fixture is signed in"),
    };
    let down = "Could not reach AnyRouter: https://x/api/v1/key: could not connect".to_string();
    match name {
        "loading" => {
            m.identity = Remote::Loading;
            m.credits = Remote::Loading;
        }
        "ready" => {}
        "stale" => {
            m.identity = Remote::Stale(me, down.clone());
            m.credits = Remote::Stale("$133.83".into(), down);
        }
        "failed" => {
            m.identity = Remote::Failed(down.clone());
            m.credits = Remote::Failed(down);
        }
        _ => unreachable!("{name}"),
    }
    m
}

const HEADER_STATES: [&str; 4] = ["loading", "ready", "stale", "failed"];

/// Rows the header takes: the logo, or one line.
fn header_rows(caps: &Caps, rows: usize) -> usize {
    if caps.layout == crate::term::Layout::Full && rows >= 20 {
        caps.mark().len()
    } else {
        1
    }
}

#[test]
fn the_header_matches_its_golden_frame_at_every_breakpoint_in_every_state() {
    // name, columns, rows
    let sizes = [
        ("wide", 120, 30),
        ("compact", 80, 24),
        ("one-line", 50, 24),
        ("tiny", 32, 24),
        ("short", 120, 16),
    ];
    for (size, cols, rows) in sizes {
        for state in HEADER_STATES {
            for ascii in [false, true] {
                let set = if ascii { "ascii" } else { "unicode" };
                let caps = caps(ascii, false, cols, rows);
                let frame = view(&header_state(state), &caps, cols, rows);
                let head = Frame {
                    lines: frame.lines[..header_rows(&caps, rows)].to_vec(),
                    selected: None,
                };
                golden(&format!("header-{size}-{state}-{set}"), &head, cols, ascii);
            }
        }
    }
}

#[test]
fn the_header_keeps_its_height_and_fits_the_width_in_every_state() {
    // WHY: a header that grows or shrinks when the account answers moves the
    // agent list under the user's cursor.
    for ascii in [false, true] {
        for cols in 28..=140 {
            for rows in [12, 17, 19, 20, 24, 40] {
                let caps = caps(ascii, false, cols, rows);
                let frames: Vec<(&str, String)> = HEADER_STATES
                    .iter()
                    .map(|s| (*s, view(&header_state(s), &caps, cols, rows).plain()))
                    .collect();
                let at = |text: &str| {
                    text.lines()
                        .position(|l| l.contains("claude"))
                        .expect("the first agent row")
                };
                let want = (at(&frames[0].1), frames[0].1.lines().count());
                for (state, text) in &frames {
                    assert_eq!(
                        (at(text), text.lines().count()),
                        want,
                        "{state} at {cols}x{rows}:\n{text}"
                    );
                    for line in text.lines() {
                        assert!(
                            text_width(line) <= cols,
                            "{state} at {cols}x{rows}: wider than {cols}: {line:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn a_field_that_is_loading_says_so_in_its_own_place() {
    let caps_at = |cols, rows| caps(false, false, cols, rows);
    let text = |m: &Launcher, cols, rows| view(m, &caps_at(cols, rows), cols, rows).plain();
    let loading = header_state("loading");
    let ready = header_state("ready");
    let wide = text(&loading, 120, 30);
    assert!(wide.contains("account  loading…"), "{wide}");
    assert!(wide.contains("credits  loading…"), "{wide}");
    // The value lands where the placeholder was.
    let col = |t: &str, label: &str, value: &str| {
        let line = t.lines().find(|l| l.contains(label)).unwrap();
        line.find(value).map(|i| line[..i].chars().count())
    };
    let done = text(&ready, 120, 30);
    assert_eq!(
        col(&wide, "credits", "loading"),
        col(&done, "credits", "$133.83")
    );
    assert!(text(&loading, 50, 24).contains("▲ anyr · loading… · loading…"));
    assert!(text(&loading, 32, 24).contains("▲ anyr · loading…"));
    let stale = text(&header_state("stale"), 120, 30);
    assert!(stale.contains("$133.83 · stale"), "{stale}");
    let failed = text(&header_state("failed"), 120, 30);
    assert!(failed.contains("credits  offline · r retry"), "{failed}");
}

#[test]
fn credits_survive_where_the_email_is_cut_in_the_middle() {
    let mut m = header_state("ready");
    m.identity = Remote::Ready(MeInfo {
        email: Some("a-very-long-address-indeed@a-long-company-domain.example".into()),
        ..MeInfo::default()
    });
    for cols in 40..=59 {
        let line = view(&m, &caps(false, false, cols, 24), cols, 24)
            .plain()
            .lines()
            .next()
            .unwrap()
            .to_string();
        assert!(line.ends_with("· $133.83"), "{cols}: {line}");
        assert!(
            line.contains('…') && line.contains(".example"),
            "{cols}: {line}"
        );
    }
    for cols in 28..40 {
        let line = view(&m, &caps(false, false, cols, 24), cols, 24).plain();
        assert!(line.lines().next().unwrap().ends_with("$133.83"), "{cols}");
    }
}

#[test]
fn a_short_window_drops_the_logo_before_the_list_loses_room() {
    let m = header_state("ready");
    let top = |rows: usize| {
        view(&m, &caps(false, false, 120, rows), 120, rows)
            .plain()
            .lines()
            .next()
            .unwrap()
            .to_string()
    };
    assert!(top(20).starts_with(crate::term::TUI_MARK_LINES[0]));
    assert!(top(19).starts_with(crate::term::MARK_LINE));
}

#[test]
fn the_logo_is_the_block_mark_when_it_fits_and_one_line_when_it_does_not() {
    let m = fixture(true);
    let top = |ascii: bool, cols: usize, rows: usize| {
        let frame = view(&m, &caps(ascii, false, cols, rows), cols, rows);
        frame
            .plain()
            .lines()
            .take(crate::term::TUI_MARK_LINES.len())
            .map(str::to_string)
            .collect::<Vec<_>>()
    };
    let wide = top(false, 80, 24);
    for (row, mark) in wide.iter().zip(crate::term::TUI_MARK_LINES) {
        assert!(row.starts_with(mark), "{wide:?}");
    }
    assert!(top(false, 40, 16)[0].starts_with(crate::term::MARK_LINE));
    let ascii = top(true, 80, 24);
    for (row, mark) in ascii.iter().zip(crate::term::MARK_ASCII_LINES) {
        assert!(row.starts_with(mark.trim_end()), "{ascii:?}");
    }
}

#[test]
fn a_list_longer_than_the_window_marks_what_is_cut_and_scrolls_to_the_cursor() {
    let mut m = expanded(true);
    let caps = caps(false, false, 40, 14);
    let text = view(&m, &caps, 40, 14).plain();
    assert!(text.contains("↓ ") && text.contains(" more"), "{text}");
    assert!(!text.contains("kilo"), "{text}");
    let kilo = super::HomeRow::Agent(crate::agents::agent("kilo").unwrap());
    while m.home_row() != Some(kilo) {
        super::update(&mut m, Msg::Key(Key::Down));
    }
    let text = view(&m, &caps, 40, 14).plain();
    assert!(text.contains("↑ ") && text.contains("kilo"), "{text}");
    assert_eq!(text.lines().count(), 14, "{text}");
    for _ in 0..m.len() {
        super::update(&mut m, Msg::Key(Key::Down));
    }
    let text = view(&m, &caps, 40, 14).plain();
    assert!(
        text.contains("config"),
        "the list ends on the last shortcut:\n{text}"
    );
}

#[test]
fn credits_show_a_mark_while_loading_and_say_when_they_failed() {
    let mut m = fixture(true);
    m.credits = Remote::Loading;
    let caps = caps(false, false, 80, 24);
    assert!(view(&m, &caps, 80, 24).plain().contains("loading…"));
    m.credits = Remote::Failed("offline".into());
    assert!(view(&m, &caps, 80, 24).plain().contains("offline"));
}

#[test]
fn the_footer_fits_and_keeps_keys_and_quit_at_every_width() {
    // WHY: at 90 columns the footer ran off the right edge and took
    // "? keys" and "q quit" with it.
    let mut failed = fixture(true);
    failed.credits = Remote::Failed("offline".into());
    let mut missing = fixture(true);
    missing.cursor = missing
        .facts
        .rows
        .iter()
        .position(|r| r.path.is_none())
        .unwrap();
    let states = [
        ("signed in", fixture(true)),
        ("signed out", fixture(false)),
        ("credits failed", failed),
        ("missing agent", missing),
    ];
    for (name, m) in &states {
        for cols in (60..=140).chain([90]) {
            let t = text(m, cols, 30);
            let footer = t.lines().last().unwrap();
            assert!(text_width(footer) <= cols, "{name} {cols}: {footer}");
            assert!(!footer.ends_with('…'), "{name} {cols}: cut: {footer}");
            assert!(footer.contains("? keys"), "{name} {cols}: {footer}");
            assert!(footer.ends_with("q quit"), "{name} {cols}: {footer}");
        }
        let typed = view(m, &caps(false, true, 80, 24), 80, 24).plain();
        let last = typed.lines().last().unwrap();
        assert!(last.ends_with("q quit"), "{name} typed line: {typed}");
    }
}

#[test]
fn a_long_config_path_keeps_its_start_and_its_file_name() {
    let long = format!("~/{}/deep/config.yaml", "projects".repeat(12));
    let mut facts = fixture_facts(&fixture_config(), true);
    facts.config_path = long.clone();
    let m = Launcher::new(facts, Screen::Settings);
    for (ascii, cols, rows) in [(false, 40, 14), (false, 80, 24), (true, 60, 20)] {
        let caps = caps(ascii, false, cols, rows);
        let text = view(&m, &caps, cols, rows).plain();
        let row = text.lines().find(|l| l.contains("config")).unwrap();
        // WHY: the user needs this path to find the file, so a path that does
        // not fit loses its middle and never its file name.
        assert!(
            row.ends_with("/deep/config.yaml") || row.ends_with("/config.yaml"),
            "{row}"
        );
        assert!(row.contains("~/projects"), "{row}");
        assert!(text_width(row) <= cols, "{row}");
    }
    let wide = view(&m, &caps(false, false, 200, 24), 200, 24).plain();
    assert!(
        wide.contains(&long),
        "a path that fits is shown whole:\n{wide}"
    );
}

fn text(m: &Launcher, cols: usize, rows: usize) -> String {
    view(m, &caps(false, false, cols, rows), cols, rows).plain()
}

fn row_with<'a>(text: &'a str, needle: &str) -> &'a str {
    text.lines()
        .find(|l| l.contains(needle))
        .unwrap_or_else(|| panic!("no row with {needle:?}:\n{text}"))
}

fn agent_screen(id: &str) -> Launcher {
    let mut m = fixture(true);
    m.screen = Screen::Agent(crate::agents::agent(id).unwrap());
    m
}

#[test]
fn missing_agents_hide_behind_one_row_below_the_installed_ones() {
    // WHY: seven agents the user does not have made Home a long list; one
    // row says how many there are and opens them.
    let m = fixture(true);
    let t = text(&m, 80, 30);
    let missing = m.facts.rows.iter().filter(|r| r.path.is_none()).count();
    let row = row_with(&t, "not installed");
    assert_eq!(
        row.trim(),
        format!("+ show not installed ({missing})"),
        "{t}"
    );
    assert!(!t.contains("pool"), "{t}");
    let at = |t: &str, id: &str| t.lines().position(|l| l.contains(id)).unwrap();
    assert!(at(&t, "grok") < at(&t, "not installed"), "{t}");
    let t = text(&expanded(true), 80, 30);
    assert_eq!(t.matches("not installed").count(), 1, "{t}");
    assert_eq!(
        row_with(&t, "not installed").trim(),
        "− hide not installed",
        "{t}"
    );
    assert!(at(&t, "grok") < at(&t, "not installed"), "{t}");
    assert!(at(&t, "not installed") < at(&t, "pool"), "{t}");
}

#[test]
fn with_nothing_installed_every_agent_shows_and_there_is_no_toggle() {
    // WHY: a new user must see what they can install, not "+ 12 not installed".
    let facts = Facts {
        rows: fixture_facts(&fixture_config(), true)
            .rows
            .into_iter()
            .map(|r| super::AgentRow { path: None, ..r })
            .collect(),
        ..fixture_facts(&fixture_config(), true)
    };
    let m = Launcher::new(facts, Screen::Home);
    assert!(!m.facts.home_rows().contains(&super::HomeRow::Missing));
    let t = text(&m, 80, 40);
    for r in &m.facts.rows {
        assert!(t.contains(r.agent.id), "{} hidden:\n{t}", r.agent.id);
    }
    assert!(!t.contains("+ ") && !t.contains("hide"), "{t}");
    assert!(
        !t.contains("show not installed"),
        "no toggle, no key for it: {t}"
    );
}

#[test]
fn the_toggle_keeps_the_cursor_on_its_agent_or_lands_on_the_toggle_row() {
    let mut m = expanded(true);
    let kilo = super::HomeRow::Agent(crate::agents::agent("kilo").unwrap());
    m.cursor = m.facts.home_rows().iter().position(|r| *r == kilo).unwrap();
    // Collapsing hides kilo, so the cursor moves to the row that shows it.
    assert_eq!(
        super::update(&mut m, Msg::Key(Key::Char('i'))),
        super::Effect::Set(crate::cmd::settings::Setting::ShowUninstalled, None)
    );
    assert_eq!(m.home_row(), Some(super::HomeRow::Missing));
    assert_eq!(
        super::update(&mut m, Msg::Key(Key::Enter)),
        super::Effect::Set(
            crate::cmd::settings::Setting::ShowUninstalled,
            Some("true".into())
        )
    );
    assert_eq!(m.home_row(), Some(super::HomeRow::Missing));
    // An agent that stays in sight keeps the cursor.
    let grok = super::HomeRow::Agent(crate::agents::agent("grok").unwrap());
    m.cursor = m.facts.home_rows().iter().position(|r| *r == grok).unwrap();
    super::update(&mut m, Msg::Key(Key::Char('i')));
    assert_eq!(m.home_row(), Some(grok));
    assert!(!m.facts.show_uninstalled);
}

#[test]
fn down_from_the_last_agent_reaches_the_toggle_then_each_shortcut() {
    use super::{Effect, HomeRow, Shortcut};
    let mut m = fixture(true);
    let installed = m.facts.rows.iter().filter(|r| r.path.is_some()).count();
    m.cursor = installed - 1;
    let mut seen = Vec::new();
    for _ in 0..4 {
        super::update(&mut m, Msg::Key(Key::Down));
        seen.push(m.home_row().unwrap());
    }
    assert_eq!(
        seen,
        [
            HomeRow::Missing,
            HomeRow::Shortcut(Shortcut::Account),
            HomeRow::Shortcut(Shortcut::Model),
            HomeRow::Shortcut(Shortcut::Config),
        ]
    );
    let enter_on = |s: Shortcut| {
        let mut m = fixture(true);
        m.cursor = m
            .facts
            .home_rows()
            .iter()
            .position(|r| *r == HomeRow::Shortcut(s))
            .unwrap();
        let effect = super::update(&mut m, Msg::Key(Key::Enter));
        (effect, m.screen)
    };
    assert_eq!(enter_on(Shortcut::Account), (Effect::None, Screen::Account));
    assert_eq!(
        enter_on(Shortcut::Model),
        (Effect::PickModel(None), Screen::Home)
    );
    assert_eq!(enter_on(Shortcut::Config), (Effect::None, Screen::Settings));
}

#[test]
fn the_footer_names_what_enter_does_on_the_row_under_the_cursor() {
    let footer = |m: &Launcher| text(m, 100, 30).lines().last().unwrap().to_string();
    let mut m = fixture(true);
    let on_agent = footer(&m);
    assert!(
        on_agent.starts_with("↵ launch") && on_agent.contains("c configure"),
        "{on_agent}"
    );
    m.cursor = m
        .facts
        .home_rows()
        .iter()
        .position(|r| *r == super::HomeRow::Missing)
        .unwrap();
    assert!(
        footer(&m).starts_with("↵ show not installed"),
        "{}",
        footer(&m)
    );
    m.cursor = m.len() - 3;
    let on_account = footer(&m);
    assert!(on_account.starts_with("↵ open"), "{on_account}");
    assert!(!on_account.contains("launch"), "{on_account}");
}

#[test]
fn the_cursor_stays_on_its_agent_when_a_reload_reorders_the_rows() {
    // WHY: installing an agent moves it up the list; the next Enter must still
    // launch the agent the cursor was on.
    let mut m = expanded(true);
    let kilo = super::HomeRow::Agent(crate::agents::agent("kilo").unwrap());
    m.cursor = m.facts.home_rows().iter().position(|r| *r == kilo).unwrap();
    let facts = Facts {
        show_uninstalled: true,
        ..facts_with(&fixture_config(), true, &["kilo"])
    };
    let moved = facts.home_rows().iter().position(|r| *r == kilo).unwrap();
    assert_ne!(moved, m.cursor, "the fixture must reorder");
    super::update(&mut m, Msg::Reloaded(facts));
    assert_eq!(m.home_row(), Some(kilo));
    assert_eq!(
        super::update(&mut m, Msg::Key(Key::Enter)),
        super::Effect::Launch(crate::agents::agent("kilo").unwrap())
    );
}

#[test]
fn a_row_names_its_own_account_before_its_model_even_in_a_narrow_window() {
    let t = text(&fixture(true), 40, 14);
    let pi = row_with(&t, "pi ");
    assert!(pi.contains("@work deepseek"), "{pi}");
    let wide = text(&fixture(true), 80, 24);
    let pi = row_with(&wide, "Pi ");
    assert!(pi.find("@work") < pi.find("deepseek"), "{pi}");
}

#[test]
fn settings_says_why_auto_update_is_off_when_the_environment_turns_it_off() {
    let mut f = (*fixture(true).facts).clone();
    f.auto_update = Some(true);
    f.update_off_by = Some("ANYR_NO_UPDATE");
    let t = text(&Launcher::new(f, Screen::Settings), 80, 24);
    assert!(t.contains("auto-update    off (ANYR_NO_UPDATE)"), "{t}");
}

#[test]
fn a_failed_sign_in_never_says_failed_twice() {
    let mut m = fixture(false);
    m.screen = Screen::Login;
    m.login = Login::Failed(crate::auth::device_start_failure(500));
    let t = text(&m, 80, 14);
    assert!(t.contains("Sign-in failed (HTTP 500)."), "{t}");
    assert!(!t.contains("Failed to"), "{t}");
    assert_eq!(t.matches("Sign-in failed").count(), 1, "{t}");
}

#[test]
fn a_broken_config_reads_the_same_on_every_screen() {
    let mut facts = (*fixture(false).facts).clone();
    facts.config_error = Some("~/.anyrouter/config.yaml: line 4: bad".into());
    for screen in [Screen::Home, Screen::Settings] {
        let t = text(&Launcher::new(facts.clone(), screen), 80, 24);
        assert!(t.contains("config unreadable · e edit"), "{t}");
        assert!(!t.contains("fix it"), "{t}");
    }
}

#[test]
fn a_long_notice_is_one_line_and_its_cause_is_on_the_keys_screen() {
    let mut m = fixture(true);
    m.notice = Some(
        "Sign-in failed: Could not reach AnyRouter: http://127.0.0.1:9/auth/cli/device connection refused"
            .into(),
    );
    // WHY: one line, cut to the width; the whole text is on `?`.
    let t = text(&m, 40, 14);
    let shown = t.lines().filter(|l| l.contains("Sign-in failed")).count();
    assert_eq!(shown, 1, "{t}");
    assert!(!t.contains("connection refused"), "{t}");
    assert!(t.lines().all(|l| text_width(l) <= 40), "{t}");
    super::update(&mut m, Msg::Key(Key::Char('?')));
    let help = text(&m, 40, 14);
    let flat = help.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("connection refused"), "{help}");
}

#[test]
fn an_install_question_shows_the_command_it_would_run() {
    let mut m = expanded(true);
    let agent = cursor_on_missing(&mut m);
    super::update(&mut m, Msg::Key(Key::Enter));
    let t = text(&m, 40, 14);
    let squeeze = |s: &str| s.split_whitespace().collect::<String>();
    assert!(squeeze(&t).contains(&squeeze(agent.install)), "{t}");
}

#[test]
fn a_failed_sign_in_wraps_its_reason() {
    let mut m = fixture(false);
    m.screen = Screen::Login;
    m.login = Login::Failed("Could not reach AnyRouter at http://10.255.255.1: timed out".into());
    let t = text(&m, 40, 14);
    let flat = t.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains("10.255.255.1: timed out"), "{t}");
}

#[test]
fn a_narrow_header_keeps_the_credits_and_cuts_a_long_handle() {
    let mut m = fixture(true);
    m.identity = Remote::Ready(MeInfo {
        username: Some("averyveryverylongusername".into()),
        ..Default::default()
    });
    let t = text(&m, 28, 12);
    assert!(t.lines().next().unwrap().contains("$133.83"), "{t}");
}

#[test]
fn the_source_of_an_inherited_value_is_not_called_default_next_to_a_default_name() {
    let t = text(&agent_screen("opencode"), 80, 24);
    let row = row_with(&t, "account");
    assert!(
        row.contains("default") && row.trim_end().ends_with("shared"),
        "{row}"
    );
    assert!(row_with(&t, "model").trim_end().ends_with("default"), "{t}");
}

#[test]
fn the_agent_screen_has_no_install_row_for_an_installed_agent_and_groups_the_tiers() {
    let t = text(&agent_screen("claude"), 120, 30);
    assert!(!t.contains("install"), "{t}");
    let heading = t.lines().position(|l| l.contains("Claude tiers")).unwrap();
    let haiku = t.lines().position(|l| l.contains("haiku")).unwrap();
    assert_eq!(haiku, heading + 1, "{t}");
    let t = text(&agent_screen("pool"), 120, 30);
    assert!(t.contains("install") && !t.contains("Claude tiers"), "{t}");
}

#[test]
fn the_account_screen_names_each_key_once_and_keeps_its_info_while_scrolling() {
    let t = text(
        &{
            let mut m = fixture(true);
            m.screen = Screen::Account;
            m
        },
        80,
        24,
    );
    assert_eq!(t.matches("sk-ar-v1-testk").count(), 1, "{t}");
    let mut facts = fixture_facts(&fixture_config(), true);
    for i in 0..30 {
        facts.accounts.push(super::AccountRow {
            name: format!("acct{i:02}"),
            key_masked: "sk-ar-v1-xxxxx…0000".into(),
            has_key: true,
            identity: None,
        });
    }
    let mut m = Launcher::new(facts, Screen::Account);
    m.identity = fixture(true).identity;
    m.credits = fixture(true).credits;
    for _ in 0..25 {
        super::update(&mut m, Msg::Key(Key::Down));
    }
    let t = text(&m, 80, 16);
    assert!(t.contains("duyet") && t.contains("$133.83"), "{t}");
    assert!(t.contains("↑") && t.contains("acct"), "{t}");
    let more: usize = t
        .lines()
        .find(|l| l.contains("↑"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|n| n.parse().ok())
        .unwrap();
    assert!(more <= m.facts.accounts.len(), "{t}");
    assert_eq!(t.lines().count(), 16, "{t}");
}

#[test]
fn a_long_path_in_the_agent_header_keeps_its_file_name() {
    let mut m = agent_screen("claude");
    let long = format!("~/{}/bin/claude", "tools".repeat(20));
    std::rc::Rc::make_mut(&mut m.facts)
        .rows
        .iter_mut()
        .for_each(|r| r.path = r.path.as_ref().map(|_| long.clone()));
    let t = text(&m, 80, 24);
    let header = t.lines().next().unwrap();
    assert!(
        header.ends_with("/claude") && text_width(header) <= 80,
        "{header}"
    );
}

#[test]
fn credits_read_as_money_and_warn_at_zero_or_below() {
    let tone_of = |raw: &str| {
        let mut m = fixture(true);
        m.credits = Remote::Ready(raw.into());
        let frame = view(&m, &caps(false, false, 80, 24), 80, 24);
        let at = frame.plain().lines().position(|l| l.contains('$')).unwrap();
        let money = frame.plain().lines().nth(at).unwrap().to_string();
        let tone = frame.lines[at]
            .iter()
            .find(|(t, _)| t.contains('$'))
            .map(|(_, tone)| *tone)
            .unwrap();
        (money, tone)
    };
    let (money, tone) = tone_of("$-12.50");
    assert!(money.contains("-$12.50 credits"), "{money}");
    assert_eq!(tone, crate::term::Tone::Warn);
    assert!(tone_of("$0.00").1 == crate::term::Tone::Warn);
    let (money, tone) = tone_of("$1234567.89");
    assert!(money.contains("$1,234,567.89"), "{money}");
    assert_eq!(tone, crate::term::Tone::Good);
}

#[test]
fn a_failed_credits_lookup_is_not_labelled_credits_twice() {
    let mut m = fixture(true);
    m.screen = Screen::Account;
    m.credits = Remote::Failed("offline".into());
    let t = text(&m, 80, 24);
    let row = row_with(&t, "credits");
    assert_eq!(
        row.split_whitespace().collect::<Vec<_>>(),
        ["credits", "unavailable", "(offline)"],
        "a failed lookup says why, never a bare 'unavailable'"
    );
}

#[test]
fn the_header_says_why_credits_are_missing_and_that_r_retries() {
    let mut m = fixture(true);
    m.credits = Remote::Failed("offline".into());
    let t = text(&m, 80, 24);
    assert!(t.contains("credits offline · r retry"), "{t}");
    m.credits = Remote::Stale("$133.83".into(), "HTTP 503".into());
    let t = text(&m, 80, 24);
    assert!(t.contains("$133.83 credits · stale"), "{t}");
    m.screen = Screen::Account;
    let t = text(&m, 80, 24);
    assert!(
        row_with(&t, "credits").contains("$133.83 (stale: HTTP 503)"),
        "{t}"
    );
}

#[test]
fn accounts_lead_with_their_profile_then_the_email_the_key_name_and_masked_key() {
    let me = crate::identity::Identity {
        email: Some("me@example.com".into()),
        username: None,
        key_name: Some("laptop".into()),
    };
    let mut facts = fixture_facts(&fixture_config(), true);
    facts.accounts[0].identity = Some(me.clone());
    facts.accounts[1].identity = Some(me);
    let t = {
        let mut m = Launcher::new(facts.clone(), Screen::Account);
        m.identity = Remote::Loading;
        text(&m, 100, 24)
    };
    let masked = &facts.accounts[0].key_masked;
    // WHY: the same account was "default", "me@example.com · laptop" and
    // "duyet · me@example.com" on different screens. Every row now reads
    // profile, email, key name, key.
    assert!(
        t.contains(&format!("default · me@example.com · laptop · {masked}")),
        "{t}"
    );
    let work = &facts.accounts[1];
    assert!(
        t.contains(&format!(
            "work · me@example.com · laptop · {}",
            work.key_masked
        )),
        "{t}"
    );
    assert_eq!(
        work.label(),
        format!("work · me@example.com · laptop · {}", work.key_masked)
    );
}

#[test]
fn a_long_model_id_never_hides_where_the_value_is_set() {
    let mut m = agent_screen("claude");
    std::rc::Rc::make_mut(&mut m.facts)
        .rows
        .iter_mut()
        .for_each(|r| {
            r.model = super::Value::Own(format!("vendor/{}", "very-long-model-name".repeat(4)))
        });
    for cols in [60, 80, 120] {
        let t = text(&m, cols, 30);
        assert!(
            row_with(&t, "model").trim_end().ends_with("set here"),
            "{cols}\n{t}"
        );
    }
    let t = text(&m, 40, 14);
    assert!(row_with(&t, "model").trim_end().ends_with('*'), "{t}");
    m.screen = Screen::Home;
    let home = text(&m, 40, 14);
    let claude = row_with(&home, "claude");
    assert!(claude.contains("@work") && claude.contains('…'), "{claude}");
}

#[test]
fn the_account_footer_does_not_change_when_the_cursor_moves() {
    let mut m = fixture(true);
    m.screen = Screen::Account;
    // WHY: the footer lost or kept `d dashboard` as the cursor moved between
    // the active account and another.
    for cols in [60, 70, 80] {
        let mut m = m.clone();
        let mut shown = Vec::new();
        for _ in 0..2 {
            let t = text(&m, cols, 24);
            let footer = t.lines().rev().nth(1).unwrap().to_string();
            shown.push(footer.contains("d dashboard"));
            assert!(
                footer.contains("x log out") && footer.contains("esc back"),
                "{footer}"
            );
            super::update(&mut m, Msg::Key(Key::Down));
        }
        assert_eq!(shown[0], shown[1], "{cols} columns");
    }
    assert!(text(&m, 80, 24).contains("d dashboard"));
}

#[test]
fn signed_out_the_footer_keeps_account_and_settings_and_the_header_hints_at_a_switch() {
    let t = text(&fixture(false), 80, 24);
    let footer = t.lines().last().unwrap();
    assert!(
        footer.contains("a account") && footer.contains("s settings"),
        "{footer}"
    );
    assert!(t.contains("a to switch account"), "{t}");
}

#[test]
fn the_key_overlay_lists_only_keys_that_act_now() {
    let mut m = fixture(true);
    super::update(&mut m, Msg::Key(Key::Char('?')));
    let t = text(&m, 80, 24);
    assert!(t.contains("launch") && !t.contains("sign in"), "{t}");
    let mut out = fixture(false);
    super::update(&mut out, Msg::Key(Key::Char('?')));
    let t = text(&out, 80, 24);
    assert!(t.contains("sign in and launch"), "{t}");
    assert!(
        !t.lines().any(|l| l.split_whitespace().eq(["↵", "launch"])),
        "{t}"
    );
}

#[test]
fn settings_names_the_default_agent() {
    let mut m = fixture(true);
    m.screen = Screen::Settings;
    let t = text(&m, 80, 24);
    assert!(row_with(&t, "default agent").contains("last used"), "{t}");
}

#[test]
fn both_logos_are_one_mark_and_the_narrow_header_uses_one_glyph() {
    for (ascii, mark) in [
        (false, crate::term::TUI_MARK_LINES),
        (true, crate::term::MARK_ASCII_LINES),
    ] {
        let t = view(&fixture(true), &caps(ascii, false, 80, 24), 80, 24).plain();
        for (row, want) in t.lines().zip(mark) {
            assert!(row.starts_with(want.trim_end()), "{row:?}");
        }
    }
    for (ascii, glyph) in [(false, '▲'), (true, '^')] {
        for (cols, rows) in [(40, 14), (28, 12)] {
            let t = view(&fixture(true), &caps(ascii, false, cols, rows), cols, rows).plain();
            assert!(t.starts_with(glyph), "{t}");
        }
    }
}

fn with_accounts(extra: super::AccountRow) -> Launcher {
    let mut m = fixture(true);
    std::rc::Rc::make_mut(&mut m.facts).accounts.push(extra);
    m.screen = Screen::Account;
    m
}

#[test]
fn every_account_row_has_one_shape_and_a_keyless_one_says_no_key() {
    // WHY: rows with and without a known owner lined up two ways, and a
    // keyless account showed the raw "<none>".
    let m = with_accounts(super::AccountRow {
        name: "spare".into(),
        key_masked: "<none>".into(),
        has_key: false,
        identity: None,
    });
    let t = text(&m, 80, 24);
    assert!(!t.contains("<none>"), "{t}");
    assert_eq!(row_with(&t, "spare").trim(), "○ spare · no key", "{t}");
    assert!(
        row_with(&t, "default").contains("default · sk-ar-v1-"),
        "{t}"
    );
    assert!(row_with(&t, "work").contains("work · sk-ar-v1-"), "{t}");
}

#[test]
fn the_toggle_has_one_name_everywhere_and_the_screen_and_its_row_share_one() {
    // WHY: the toggle was "+ 8 not installed", "show all", "show" and "hide
    // missing"; the "config" row opened "Settings".
    let m = fixture(true);
    let t = text(&m, 100, 30);
    assert!(
        row_with(&t, "not installed").contains("show not installed"),
        "{t}"
    );
    assert!(
        !t.contains("show all") && !t.contains("hide missing"),
        "{t}"
    );
    let t = text(&expanded(true), 100, 30);
    assert!(
        row_with(&t, "not installed").contains("hide not installed"),
        "{t}"
    );
    let mut m = fixture(true);
    m.cursor = m
        .facts
        .home_rows()
        .iter()
        .position(|r| *r == super::HomeRow::Shortcut(super::Shortcut::Config))
        .unwrap();
    let t = text(&m, 100, 30);
    assert!(
        row_with(&t, "~/.anyrouter").starts_with("❯ settings"),
        "{t}"
    );
    m.screen = Screen::Settings;
    assert!(text(&m, 100, 30).contains("Settings"));
}

#[test]
fn the_row_under_the_cursor_says_what_exacto_tools_yolo_and_1m_mean() {
    // WHY: four switches with no words on screen for what they do.
    for (field, word) in [
        (super::Field::Yolo, "permission prompts"),
        (super::Field::Exacto, "tool calls exactly"),
        (super::Field::Tools, "tool support"),
        (super::Field::Context1m, "1M-token"),
    ] {
        let mut m = agent_screen("claude");
        m.cursor = m.fields().iter().position(|f| *f == field).unwrap();
        let t = text(&m, 100, 30);
        let footer: Vec<&str> = t.lines().rev().take(4).collect();
        assert!(footer.iter().any(|l| l.contains(word)), "{field:?}:\n{t}");
    }
    // The row of an agent that shows the tags says what they mean on Home.
    let m = fixture(true);
    let grok = crate::agents::agent("grok").unwrap();
    let mut on_grok = m.clone();
    on_grok.cursor = m
        .facts
        .home_rows()
        .iter()
        .position(|r| *r == super::HomeRow::Agent(grok))
        .unwrap();
    assert!(text(&on_grok, 100, 30).contains("exacto: providers"));
    assert!(
        !text(&m, 100, 30).contains("exacto: providers"),
        "not on a row without it"
    );
}

#[test]
fn a_routing_switch_says_set_here_when_it_is_on() {
    let mut m = agent_screen("claude");
    let Screen::Agent(agent) = m.screen else {
        unreachable!()
    };
    let facts = std::rc::Rc::make_mut(&mut m.facts);
    facts
        .rows
        .iter_mut()
        .find(|r| r.agent.id == agent.id)
        .unwrap()
        .tools = true;
    let t = text(&m, 100, 30);
    assert!(
        row_with(&t, "tools").contains("on") && row_with(&t, "tools").contains("set here"),
        "{t}"
    );
    assert!(row_with(&t, "exacto").contains("default"), "{t}");
}

#[test]
fn the_claude_tiers_are_a_heading_with_indented_rows() {
    let t = text(&agent_screen("claude"), 80, 30);
    assert!(
        row_with(&t, "Claude tiers").contains("── Claude tiers"),
        "{t}"
    );
    assert!(row_with(&t, "haiku").starts_with("    haiku"), "{t}");
}

#[test]
fn the_footer_sits_on_the_bottom_row_whatever_the_list_length() {
    // WHY: the footer floated up under a short list.
    for (cols, rows) in [(80, 24), (100, 40), (60, 30)] {
        for m in [fixture(true), agent_screen("claude"), {
            let mut m = fixture(true);
            m.screen = Screen::Settings;
            m
        }] {
            let frame = view(&m, &caps(false, false, cols, rows), cols, rows);
            assert_eq!(frame.lines.len(), rows, "{cols}x{rows}");
            let last: String = frame
                .lines
                .last()
                .unwrap()
                .iter()
                .map(|(t, _)| t.as_str())
                .collect();
            let hint = last.trim();
            assert!(
                hint.contains("? keys") || hint.starts_with('$'),
                "{cols}x{rows}: {last:?}"
            );
        }
    }
}

#[test]
fn a_notice_keeps_a_line_of_its_own_below_the_logo_and_the_list_sits_under_the_header_when_idle() {
    // WHY: the notice sat against the logo's last row. An idle page keeps one
    // blank row under the header, not the three a reserved notice row cost.
    let mut m = fixture(true);
    let quiet = text(&m, 80, 24);
    let row_of = |t: &str| t.lines().position(|l| l.contains("claude  ")).unwrap();
    let logo_end = quiet.lines().position(|l| l.contains("▀█▄▀█▄")).unwrap();
    assert_eq!(row_of(&quiet), logo_end + 2, "{quiet}");
    m.notice = Some("Could not reach the gateway.".into());
    let loud = text(&m, 80, 24);
    assert_eq!(row_of(&loud), row_of(&quiet) + 2, "{loud}");
    let at = loud
        .lines()
        .position(|l| l.contains("Could not reach"))
        .unwrap();
    assert!(
        loud.lines().nth(at - 1).unwrap().trim().is_empty(),
        "a gap above the notice:\n{loud}"
    );
    assert!(
        loud.lines().nth(at - 2).unwrap().contains('▀'),
        "the logo's last row:\n{loud}"
    );
    assert!(
        loud.lines().nth(at + 1).unwrap().trim().is_empty(),
        "a gap below the notice:\n{loud}"
    );
}

#[test]
fn the_help_overlay_scrolls_to_every_key_in_a_short_window() {
    // WHY: at 80x10 the overlay said "↓ 6 more" and any key closed it.
    let mut m = fixture(true);
    super::update(&mut m, Msg::Key(Key::Char('?')));
    let first = text(&m, 80, 10);
    assert!(first.contains("more"), "{first}");
    let last_key = text(&m, 80, 200)
        .lines()
        .rfind(|l| l.starts_with("  "))
        .unwrap()
        .trim()
        .to_string();
    assert!(
        !first.contains(&last_key),
        "the last key starts below the fold:\n{first}"
    );
    for _ in 0..40 {
        super::update(&mut m, Msg::Key(Key::Down));
    }
    let end = text(&m, 80, 10);
    assert!(end.contains(&last_key), "{end}");
    assert!(m.modal.is_some(), "scrolling does not close it");
    super::update(&mut m, Msg::Key(Key::Esc));
    assert!(m.modal.is_none());
}

#[test]
fn a_long_input_loses_its_start_not_its_end() {
    // WHY: 90 typed characters hid what the user had just typed.
    let mut m = agent_screen("claude");
    let Screen::Agent(agent) = m.screen else {
        unreachable!()
    };
    let typed: String = (0..90).map(|i| char::from(b'a' + (i % 26) as u8)).collect();
    m.modal = Some(super::Modal::Input {
        field: super::InputField::Args(agent),
        text: format!("{typed}END"),
    });
    let t = text(&m, 40, 14);
    let row = row_with(&t, "args");
    assert!(row.trim_end().ends_with("END_"), "{row:?}");
    assert!(row.contains('…') && text_width(row) <= 40, "{row:?}");
}

#[test]
fn the_default_agent_picker_lists_last_used_and_each_installed_agent() {
    let mut m = fixture(true);
    m.screen = Screen::Settings;
    m.cursor = super::PREFS
        .iter()
        .position(|p| *p == super::Pref::Agent)
        .unwrap();
    super::update(&mut m, Msg::Key(Key::Enter));
    let t = text(&m, 80, 24);
    for want in ["last used", "claude", "opencode", "pi"] {
        assert!(
            t.lines()
                .any(|l| l.trim_start_matches(['❯', ' ']) == want
                    || l.contains(&format!("  {want}"))),
            "{want}:\n{t}"
        );
    }
    assert!(t.contains("↵ select"), "{t}");
}

fn ready(m: &mut Launcher) {
    super::update(
        m,
        Msg::Update(Update::Ready {
            version: "0.1.47".into(),
        }),
    );
}

#[test]
fn a_staged_update_gets_one_quiet_line_and_a_footer_key() {
    // WHY: the update is offered, never forced. Idle shows neither the line
    // nor the key; the line takes a row and its blank below.
    let mut m = fixture(true);
    let idle = text(&m, 80, 24);
    assert!(!idle.contains("restart to apply"), "{idle}");
    ready(&mut m);
    let shown = text(&m, 80, 24);
    assert!(
        shown.contains("anyr 0.1.47 is ready · U restart to apply"),
        "{shown}"
    );
    let footer = shown.lines().last().unwrap();
    assert!(footer.contains("U restart to apply"), "{footer:?}");
    let row_of = |t: &str| t.lines().position(|l| l.contains("claude  ")).unwrap();
    assert_eq!(row_of(&idle) + 2, row_of(&shown), "{shown}");
    super::update(&mut m, Msg::Key(Key::Char('?')));
    assert!(text(&m, 80, 40).contains("restart to apply"));
}

#[test]
fn the_update_line_is_ascii_in_an_ascii_frame_and_the_frame_is_pinned() {
    let mut m = fixture(true);
    ready(&mut m);
    golden(
        "home_update_ready",
        &view(&m, &caps(false, false, 80, 24), 80, 24),
        80,
        false,
    );
    golden(
        "home_update_ready_ascii",
        &view(&m, &caps(true, false, 40, 14), 40, 14),
        40,
        true,
    );
}

#[test]
fn a_failed_update_shows_its_reason_whole_and_offers_no_restart() {
    // WHY: a cut reason hides the cause, and the old version keeps running,
    // so there is nothing to restart into.
    let mut m = fixture(true);
    let reason = "pending 0.1.47 changed on disk since it was verified; discarded";
    super::update(
        &mut m,
        Msg::Update(Update::Failed {
            reason: reason.into(),
        }),
    );
    let t = text(&m, 40, 20);
    let flat = t.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(flat.contains(&format!("Update failed: {reason}")), "{t}");
    assert!(!t.contains("U restart"), "{t}");
}

/// The last non-blank line that is not the command echo: the footer.
fn footer_of(t: &str) -> &str {
    t.lines()
        .rfind(|l| !l.trim().is_empty() && !l.starts_with("$ "))
        .unwrap()
}

#[test]
fn every_footer_says_key_then_verb_with_one_separator() {
    // WHY: the footers spaced their keys two ways, a narrow one with two
    // spaces and a wide one with three, and the pickers used dots.
    let screens = [
        Screen::Home,
        Screen::Account,
        Screen::Settings,
        Screen::Login,
        Screen::Agent(crate::agents::agent("claude").unwrap()),
    ];
    for screen in screens {
        for cols in [28, 40, 60, 80, 120] {
            let mut m = fixture(true);
            m.screen = screen;
            m.login = Login::Failed("no".into());
            let t = text(&m, cols, 24);
            let footer = footer_of(&t);
            assert!(!footer.contains('·'), "{screen:?} {cols}: {footer}");
            for pair in footer.split("   ") {
                assert!(
                    !pair.contains("  "),
                    "{screen:?} {cols}: keys are one space from their verb, three apart: {footer:?}"
                );
            }
        }
    }
}

#[test]
fn enter_has_one_verb_per_kind_of_row_and_a_question_says_yes_or_no() {
    // WHY: Enter was labelled choose, edit, change, select or confirm for the
    // same act, and the install question said "esc no" though n works too.
    for screen in [
        Screen::Settings,
        Screen::Agent(crate::agents::agent("claude").unwrap()),
    ] {
        let mut m = fixture(true);
        m.screen = screen;
        for cursor in 0..m.len() {
            m.cursor = cursor;
            for b in super::bindings(&m).filter(|b| b.glyph == "↵" && b.acts(&m)) {
                assert!(
                    !["choose", "change", "confirm"].contains(&b.label),
                    "{screen:?} row {cursor}: {}",
                    b.label
                );
            }
        }
    }
    let mut m = fixture(true);
    m.screen = Screen::Settings;
    m.cursor = super::PREFS
        .iter()
        .position(|p| *p == super::Pref::Agent)
        .unwrap();
    super::update(&mut m, Msg::Key(Key::Enter));
    assert!(footer_of(&text(&m, 80, 24)).starts_with("↑↓ move   ↵ select   esc cancel"));
    let mut m = fixture(true);
    m.cursor = m.facts.rows.iter().position(|r| r.path.is_some()).unwrap();
    m.modal = Some(super::Modal::Confirm {
        question: "Switch?".into(),
        yes: super::Effect::None,
    });
    assert_eq!(footer_of(&text(&m, 80, 24)), "y yes   n no");
}

#[test]
fn the_help_overlay_offers_scroll_only_when_it_scrolls() {
    // WHY: "↑↓ scroll" showed over a list that fits the window.
    let mut m = fixture(true);
    super::update(&mut m, Msg::Key(Key::Char('?')));
    assert!(!footer_of(&text(&m, 80, 60)).contains("scroll"));
    assert!(footer_of(&text(&m, 80, 10)).contains("↑↓ scroll"));
}

#[test]
fn a_config_that_cannot_be_read_never_says_not_signed_in() {
    // WHY: "not signed in" sent the user to sign in over a file that still
    // held their keys.
    let mut facts = (*fixture(false).facts).clone();
    facts.config_error = Some("~/.anyrouter/config.yaml: line 4: bad".into());
    let m = Launcher::new(facts.clone(), Screen::Home);
    for (cols, rows) in [(120, 30), (80, 24), (60, 12), (40, 12)] {
        let t = text(&m, cols, rows);
        assert!(t.contains("config unreadable"), "{cols}: {t}");
        assert!(!t.contains("not signed in"), "{cols}: {t}");
    }
    let t = text(&Launcher::new(facts.clone(), Screen::Account), 80, 24);
    assert!(!t.contains("not signed in"), "{t}");
    assert!(!super::view::listing(&facts).contains("not signed in"));
}

#[test]
fn an_offline_header_says_retry_once() {
    // WHY: the account and the credits both said "r retry".
    let mut m = fixture(true);
    m.identity = Remote::Failed("offline".into());
    m.credits = Remote::Failed("offline".into());
    std::rc::Rc::make_mut(&mut m.facts).accounts[0].identity = None;
    for (cols, rows) in [(120, 30), (80, 24)] {
        let t = text(&m, cols, rows);
        assert_eq!(t.matches("· r retry").count(), 1, "{cols}: {t}");
        assert_eq!(t.matches("offline").count(), 1, "{cols}: {t}");
    }
}

#[test]
fn one_account_reads_profile_then_email_on_every_screen() {
    // WHY: the same account was "default", "me@example.com · laptop" and
    // "duyet · me@example.com" on different screens.
    let me = crate::identity::Identity {
        email: Some("me@example.com".into()),
        username: Some("duyet".into()),
        key_name: Some("laptop".into()),
    };
    let mut facts = fixture_facts(&fixture_config(), true);
    facts.accounts[0].identity = Some(me.clone());
    facts.accounts[1].identity = Some(me);
    let mut home = Launcher::new(facts.clone(), Screen::Home);
    home.identity = fixture(true).identity;
    let t = text(&home, 120, 30);
    // The header names the account; the shortcut row says what its key does.
    assert!(
        t.contains("account  default · me@example.com"),
        "header: {t}"
    );
    assert_eq!(t.matches("me@example.com").count(), 1, "{t}");
    assert!(row_with(&t, "account   ").contains("switch · keys"), "{t}");
    let agent = Launcher::new(
        facts.clone(),
        Screen::Agent(crate::agents::agent("claude").unwrap()),
    );
    let t = text(&agent, 120, 30);
    assert!(
        row_with(&t, "account").contains("work · me@example.com"),
        "{t}"
    );
    let account = Launcher::new(facts, Screen::Account);
    let t = text(&account, 120, 30);
    assert!(t.contains("work · me@example.com · laptop"), "{t}");
}

#[test]
fn a_notice_in_a_one_line_header_keeps_a_blank_line_below_it() {
    // WHY: on a narrow window the notice sat against the header.
    let mut m = fixture(true);
    m.notice = Some("Removed \"work\".".into());
    let t = text(&m, 40, 16);
    let at = t.lines().position(|l| l.contains("Removed")).unwrap();
    assert!(t.lines().nth(at - 1).unwrap().trim().is_empty(), "{t}");
    assert!(t.lines().nth(at - 2).unwrap().starts_with('▲'), "{t}");
}

#[test]
fn a_narrow_home_drops_the_note_before_it_cuts_the_model() {
    // WHY: "model  anyrouter/a…  shared default" kept the note and cut the value.
    let m = fixture(true);
    let t = text(&m, 40, 16);
    let row = row_with(&t, "model   ");
    assert!(row.ends_with("anyrouter/auto"), "{row}");
    assert!(text(&m, 80, 24).contains("anyrouter/auto  shared default"));
}

#[test]
fn a_typed_list_cuts_the_path_and_keeps_the_file_name() {
    // WHY: the number in front took room the row did not count, so the line
    // was cut at the end and the file name read "confi...".
    let m = fixture(true);
    for cols in [30, 34, 40, 50] {
        let t = view(&m, &caps(false, true, cols, 24), cols, 24).plain();
        let row = row_with(&t, "settings");
        assert!(row.ends_with("/config.yaml"), "{cols}: {row}");
        assert!(text_width(row) <= cols, "{cols}: {row}");
    }
}

#[test]
fn a_saved_effort_shows_on_its_agent_row_and_an_unset_one_adds_nothing() {
    // WHY: design A's card has an EFFORT column; the row must say what the
    // next launch will use, and stay as short as before when nothing is saved.
    let mut cfg = fixture_config();
    settings::set(
        &mut cfg,
        "launcher.claude.effort",
        &Setting::Effort("claude".into()),
        Some("xhigh"),
    )
    .unwrap();
    let m = Launcher::new(fixture_facts(&cfg, true), Screen::Home);
    let t = text(&m, 120, 30);
    assert!(
        row_with(&t, "Claude Code").contains("· effort xhigh"),
        "{t}"
    );
    assert!(!row_with(&t, "OpenCode").contains("effort"), "{t}");
    assert!(!text(&fixture(true), 120, 30).contains("effort"));
}
