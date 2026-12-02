//! Golden frames: every screen at five widths in both glyph sets, compared
//! with the files in `src/launcher/frames/`. `ANYR_BLESS=1` rewrites them.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::view::{view, Frame};
use super::{Device, Facts, Key, Launcher, Login, Msg, Remote, Screen, Seen};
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
    let seen = Seen {
        key: signed_in.then(|| KEY.to_string()),
        base_url: "https://anyrouter.dev/api".into(),
        config_path: "~/.anyrouter/config.yaml".into(),
        bin: "anyr".into(),
        preferred: Some("claude".into()),
        config_error: None,
    };
    let installed = |a: &'static crate::agents::Agent| {
        INSTALLED
            .contains(&a.id)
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
    }
    m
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

#[test]
fn the_logo_is_the_block_mark_when_it_fits_and_one_line_when_it_does_not() {
    let m = fixture(true);
    let top = |ascii: bool, cols: usize, rows: usize| {
        let frame = view(&m, &caps(ascii, false, cols, rows), cols, rows);
        frame
            .plain()
            .lines()
            .take(4)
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
    let mut m = fixture(true);
    let caps = caps(false, false, 40, 14);
    let text = view(&m, &caps, 40, 14).plain();
    assert!(text.contains("↓ 2 more"), "{text}");
    assert!(!text.contains("kilo"), "{text}");
    for _ in 0..m.facts.rows.len() {
        super::update(&mut m, Msg::Key(Key::Down));
    }
    let text = view(&m, &caps, 40, 14).plain();
    assert!(text.contains("↑ 2 more") && text.contains("kilo"), "{text}");
    assert_eq!(text.lines().count(), 14, "{text}");
}

#[test]
fn credits_show_a_mark_while_loading_and_say_when_they_failed() {
    let mut m = fixture(true);
    m.credits = Remote::Loading;
    let caps = caps(false, false, 80, 24);
    assert!(view(&m, &caps, 80, 24).plain().contains("… credits"));
    m.credits = Remote::Failed("offline".into());
    assert!(view(&m, &caps, 80, 24)
        .plain()
        .contains("credits unavailable"));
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
