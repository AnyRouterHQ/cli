//! `anyr codex`, `anyr grok` and `anyr crush` with a model team: what the agent
//! can read while it runs, and that the user's own setup is as it was.
#![cfg(unix)]

mod common;
use common::{unique_temp_dir, KEY};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

const TEAM: &str = "team:\n  think: t/think\n  fast: f/fast\n";
/// The user's own setup, which no launch may touch.
const OWN: [(&str, &str); 4] = [
    (".codex/config.toml", "model = \"own/m\"\n"),
    (".grok/config.toml", "[ui]\ntheme = \"own\"\n"),
    (".grok/skills/mine/SKILL.md", "Mine.\n"),
    (
        ".config/crush/crush.json",
        r#"{"models":{"small":{"provider":"own","model":"own/s"}}}"#,
    ),
];

/// Runs a stand-in agent, which prints its argv, the role files it was given
/// and its config, as they are while it runs. Returns its stdout and stderr.
fn launch(dir: &Path, agent: &str, config: &str, args: &[&str]) -> (String, String) {
    let bin = dir.join("agent");
    let script = r#"#!/bin/sh
[ "$1" = --version ] && echo 1.0.0 && exit
printf '%s\n' "$@"
for a in "$@"; do case "$a" in *.config_file=*) f="${a#*=\"}"; cat "${f%\"}";; esac; done
[ -n "$GROK_HOME" ] && cat "$GROK_HOME/config.toml" "$GROK_HOME"/agents/*.md 2>/dev/null
[ -n "$CRUSH_GLOBAL_CONFIG" ] && cat "$CRUSH_GLOBAL_CONFIG/crush.json"
exit 0
"#;
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    for (name, text) in OWN.into_iter().chain([("anyr/config.yaml", config)]) {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .args([agent, "--model", "m/main", "--key", KEY, "--no-mcp"])
        .args(["--command-path", bin.to_str().unwrap()])
        .args(args)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_PREFLIGHT", "1")
        .env("ANYROUTER_HOME", dir.join("anyr"))
        .env("ANYROUTER_BASE_URL", "http://127.0.0.1:9/api")
        .env("HOME", dir)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("CRUSH_GLOBAL_CONFIG")
        .env_remove("GROK_HOME")
        .env_remove("CODEX_HOME")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(out.status.success(), "{agent}: {out:?}");
    // WHY: a launch once changed the user's settings, and the agent they start
    // without anyr reads only these.
    for (name, text) in OWN {
        assert_eq!(std::fs::read_to_string(dir.join(name)).unwrap(), text);
    }
    for home in [".codex", ".grok"] {
        assert!(!dir.join(home).join("agents").exists());
    }
    assert_eq!(
        std::fs::read_dir(dir.join(".grok/skills")).unwrap().count(),
        1
    );
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (text(out.stdout), text(out.stderr))
}

#[test]
fn codex_gets_a_role_with_its_own_model_for_this_launch_only() {
    let dir = unique_temp_dir("anyr-codex-team");
    let (seen, _) = launch(&dir, "codex", TEAM, &["--code", "c/flag"]);
    for (role, id) in [("think", "t/think"), ("code", "c/flag"), ("fast", "f/fast")] {
        assert!(
            seen.contains(&format!("agents.anyr-{role}.description=")),
            "{seen}"
        );
        assert!(seen.contains(&format!("model = \"{id}\"\n")), "{seen}");
    }
    assert!(!dir.join("anyr/run").read_dir().unwrap().any(|_| true));
    let (seen, _) = launch(&dir, "codex", "", &[]);
    assert!(!seen.contains("agents."), "{seen}");
}

#[test]
fn grok_gets_the_team_and_loses_a_role_that_is_no_longer_set() {
    let dir = unique_temp_dir("anyr-grok-team");
    let (seen, _) = launch(&dir, "grok", TEAM, &[]);
    for id in ["m/main", "t/think", "f/fast"] {
        assert!(seen.contains(&format!("[model.\"{id}\"]")), "{seen}");
    }
    assert!(seen.contains("session_summary = \"f/fast\""), "{seen}");
    // WHY: Grok takes quotes around the id as part of it and finds no model.
    assert!(seen.contains("name: anyr-think\n") && seen.contains("model: t/think\n"));
    assert!(seen.contains("theme = \"own\""), "{seen}");
    // WHY: Grok's private home outlives the launch.
    let (seen, _) = launch(&dir, "grok", "team:\n  fast: f/fast\n", &[]);
    assert!(
        seen.contains("anyr-fast") && !seen.contains("t/think"),
        "{seen}"
    );
}

#[test]
fn crush_takes_fast_as_its_small_model_and_says_what_it_cannot_use() {
    let dir = unique_temp_dir("anyr-crush-team");
    let models = |args: &[&str], config: &str| {
        let (seen, notes) = launch(&dir, "crush", config, args);
        let json = &seen[seen.find("{\n").unwrap()..];
        let config: serde_json::Value = serde_json::from_str(json).unwrap();
        (config, notes)
    };
    let (config, notes) = models(&["--think", "t/flag"], TEAM);
    assert_eq!(config["models"]["large"]["model"], "m/main");
    assert_eq!(config["models"]["small"]["model"], "f/fast");
    // WHY: Crush refuses a slot whose model its provider does not list.
    let listed = config["providers"]["anyrouter"]["models"].to_string();
    assert!(listed.contains("\"f/fast\""), "{listed}");
    assert!(notes.contains("ignoring --think"), "{notes}");
    let (config, _) = models(&[], "");
    assert_eq!(config["models"]["small"]["model"], "m/main");
}
