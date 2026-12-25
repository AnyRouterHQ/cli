//! `/model` inside `anyr claude` must not leave a gateway model as the default
//! of a plain `claude`. The stand-in agent saves settings the way Claude does.
#![cfg(unix)]

mod common;
use common::{unique_temp_dir, KEY};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// `anyr claude`, where the agent runs `script` with `$S` as its settings file.
fn launch(dir: &Path, script: &str) -> Command {
    let agent = dir.join("claude");
    std::fs::write(
        &agent,
        format!("#!/bin/sh\nS=\"$CLAUDE_CONFIG_DIR/settings.json\"\n{script}\n"),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.args(["claude", "--model", "owner/m", "--key", KEY])
        .env("ANYROUTER_HOME", dir)
        .env("HOME", dir)
        .env("CLAUDE_CONFIG_DIR", dir)
        .env("ANYROUTER_CLAUDE_PATH", &agent)
        .env("ANYROUTER_BASE_URL", "http://127.0.0.1:9/api")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

#[test]
fn a_model_saved_in_the_session_is_undone_and_other_edits_stay() {
    let dir = unique_temp_dir("anyr-claude-leak");
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("settings.json");
    std::fs::write(&settings, r#"{"z":1,"model":"opus"}"#).unwrap();
    std::fs::set_permissions(&settings, std::fs::Permissions::from_mode(0o664)).unwrap();
    let out = launch(
        &dir,
        r#"printf '{"z":2,"model":"owner/m","a":3}' > "$S"; exit 7"#,
    )
    .output()
    .unwrap();
    assert_eq!(out.status.code(), Some(7), "{out:?}");
    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        r#"{"z":2,"model":"opus","a":3}"#
    );
    let mode = std::fs::metadata(&settings).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o664);
}

#[test]
fn a_closed_terminal_still_restores_the_model() {
    let dir = unique_temp_dir("anyr-claude-hup");
    std::fs::create_dir_all(&dir).unwrap();
    // No settings file yet. The agent hangs up its parent, then exits.
    let out = launch(
        &dir,
        r#"printf '{"model":"owner/m"}' > "$S"; kill -HUP $PPID; sleep 0.3"#,
    )
    .output()
    .unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(
        std::fs::read_to_string(dir.join("settings.json")).unwrap(),
        "{}"
    );
}
