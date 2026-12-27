//! `/model` inside `anyr claude` must not leave a gateway model as the default
//! of a plain `claude`. The stand-in agent saves settings the way Claude does.
#![cfg(unix)]

mod common;
use common::{unique_temp_dir, TempDir, KEY};
use std::os::unix::fs::PermissionsExt;
#[cfg(target_os = "linux")]
use std::os::unix::io::AsRawFd;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// `anyr claude`, where the agent runs `script` with `$S` as its settings file.
fn launch(dir: &Path, script: &str) -> Command {
    launch_as(dir, "claude", dir, script)
}

/// Like `launch`, with its own agent file so sessions can overlap. `$D` is the
/// shared directory and `config` is Claude's config directory.
fn launch_as(dir: &Path, name: &str, config: &Path, script: &str) -> Command {
    let agent = dir.join(name);
    std::fs::write(
        &agent,
        format!(
            "#!/bin/sh\nD=\"{}\"\nS=\"$CLAUDE_CONFIG_DIR/settings.json\"\n{script}\n",
            dir.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.args(["claude", "--model", "owner/m", "--key", KEY])
        .env("ANYROUTER_HOME", dir)
        .env("HOME", dir)
        .env("CLAUDE_CONFIG_DIR", config)
        .env("ANYROUTER_CLAUDE_PATH", &agent)
        .env("ANYROUTER_BASE_URL", "http://127.0.0.1:9/api")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

/// Script line: wait for the test to create `$D/{name}`, for at most 20 s.
fn wait_for(name: &str) -> String {
    format!("i=0; while [ ! -f \"$D/{name}\" ] && [ $i -lt 1000 ]; do sleep 0.02; i=$((i+1)); done")
}

fn await_marker(path: &Path) {
    let started = Instant::now();
    while !path.exists() {
        assert!(started.elapsed() < Duration::from_secs(20), "no {path:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pick(model: &str) -> String {
    format!(r#"printf '{{"model":"{model}"}}' > "$S""#)
}

/// A session that saves `first`, waits for `$D/go-{name}`, saves `then` and exits.
fn session(dir: &Path, name: &str, first: &str, then: &str) -> Child {
    let wait = wait_for(&format!("go-{name}"));
    let script = format!("{first}\ntouch \"$D/ready-{name}\"\n{wait}\n{then}");
    let child = launch_as(dir, name, dir, &script).spawn().unwrap();
    await_marker(&dir.join(format!("ready-{name}")));
    child
}

fn finish(dir: &Path, name: &str, child: Child) {
    std::fs::write(dir.join(format!("go-{name}")), "").unwrap();
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

fn run(dir: &Path, script: &str) {
    let out = launch(dir, script).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

fn saved(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("settings.json")).unwrap()
}

fn start_with(prefix: &str, settings: &str) -> TempDir {
    let dir = unique_temp_dir(prefix);
    std::fs::write(dir.join("settings.json"), settings).unwrap();
    dir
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

/// A dotfiles link stays a link, and a private file stays private.
#[test]
fn a_linked_private_settings_file_keeps_its_link_and_mode() {
    let dir = unique_temp_dir("anyr-claude-link");
    std::fs::create_dir_all(dir.join("dots")).unwrap();
    let target = dir.join("dots/settings.json");
    std::fs::write(&target, r#"{"z":1,"model":"opus"}"#).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
    let link = dir.join("settings.json");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    run(&dir, r#"printf '{"z":2,"model":"owner/m"}' > "$S""#);
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        r#"{"z":2,"model":"opus"}"#
    );
    assert_eq!(std::fs::read_link(&link).unwrap(), target);
    let mode = std::fs::metadata(&target).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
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

const OPUS: &str = r#"{"model":"opus"}"#;

#[test]
fn overlapping_sessions_end_on_the_model_from_before_the_first() {
    let dir = start_with("anyr-claude-overlap", OPUS);
    let a = session(&dir, "a", &pick("a/one"), "");
    let b = session(&dir, "b", "", &pick("b/two"));
    finish(&dir, "a", a);
    assert_eq!(saved(&dir), OPUS);
    finish(&dir, "b", b);
    assert_eq!(saved(&dir), OPUS);
}

/// A clean exit must not forget the model while another session still runs.
#[test]
fn a_session_started_after_one_of_two_left_still_restores() {
    let dir = start_with("anyr-claude-third", OPUS);
    let a = session(&dir, "a", "", "");
    let b = session(&dir, "b", "", "");
    finish(&dir, "a", a);
    std::fs::write(dir.join("settings.json"), r#"{"model":"b/two"}"#).unwrap();
    let c = session(&dir, "c", "", "");
    finish(&dir, "b", b);
    finish(&dir, "c", c);
    assert_eq!(saved(&dir), OPUS);
}

#[test]
fn the_run_after_a_killed_one_restores_the_model() {
    for (before, want) in [(OPUS, OPUS), ("{}", "{}")] {
        let dir = start_with("anyr-claude-kill", before);
        let script = format!("{}; kill -KILL $PPID", pick("a/one"));
        let out = launch(&dir, &script).output().unwrap();
        assert_eq!(out.status.code(), None, "{out:?}");
        run(&dir, "");
        assert_eq!(saved(&dir), want);
    }
}

#[test]
fn a_gateway_default_set_by_the_user_is_kept() {
    let dir = start_with("anyr-claude-own", OPUS);
    run(&dir, &pick("a/one"));
    let own = r#"{"model":"x/y"}"#;
    std::fs::write(dir.join("settings.json"), own).unwrap();
    run(&dir, &pick("a/one"));
    assert_eq!(saved(&dir), own);
    let a = session(&dir, "a", &pick("a/one"), "");
    let b = session(&dir, "b", "", "");
    finish(&dir, "a", a);
    finish(&dir, "b", b);
    assert_eq!(saved(&dir), own);
}

#[test]
fn an_empty_settings_file_is_still_guarded() {
    let dir = start_with("anyr-claude-empty", "");
    run(&dir, &pick("a/one"));
    assert_eq!(saved(&dir), "{}");
}

#[test]
fn a_byte_order_mark_is_guarded_and_kept() {
    let before = "\u{feff}{\"model\":\"opus\"}";
    let dir = start_with("anyr-claude-bom", before);
    run(&dir, r#"printf '\357\273\277{"model":"a/one"}' > "$S""#);
    assert_eq!(saved(&dir), before);
}

/// Stderr can stop taking writes, as a closed terminal does. Here the agent
/// fills a pipe nobody reads, so every later write to it fails.
#[cfg(target_os = "linux")]
#[test]
fn a_failed_restore_with_dead_stderr_keeps_the_exit_code() {
    let dir = start_with("anyr-claude-stderr", "");
    let config = dir.join("config");
    std::fs::create_dir(&config).unwrap();
    std::fs::write(config.join("settings.json"), OPUS).unwrap();
    let script = format!(
        "{}; chmod 555 \"$CLAUDE_CONFIG_DIR\"; head -c 1000000 /dev/zero >&2; exit 7",
        pick("a/one")
    );
    let (_unread, full) = std::io::pipe().unwrap();
    // SAFETY: fcntl on a descriptor this test owns.
    unsafe { libc::fcntl(full.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) };
    let out = launch_as(&dir, "claude", &config, &script)
        .stderr(full)
        .output()
        .unwrap();
    std::fs::set_permissions(&config, std::fs::Permissions::from_mode(0o755)).unwrap();
    // The restore did fail, so the failure message was written.
    assert!(std::fs::read_to_string(config.join("settings.json"))
        .unwrap()
        .contains("a/one"));
    assert_eq!(out.status.code(), Some(7), "{out:?}");
}
