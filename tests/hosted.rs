//! Agents that another app starts: `anyr acp` and the wrapper files `anyr t3`
//! puts into T3 Code. Fake agents on disk print what reaches them.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use serde_json::{json, Value};

const KEY: &str = "sk-ar-v1-hosted0123456789abcdef";

struct Home {
    dir: common::TempDir,
}

impl Home {
    /// A signed-in config and a PATH holding fake `names` and nothing else.
    fn new(tag: &str, names: &[&str]) -> Home {
        let dir = common::unique_temp_dir(&format!("anyr-hosted-{tag}"));
        let home = Home { dir };
        std::fs::create_dir_all(home.path("bin")).unwrap();
        for name in names {
            common::install_agent(&home.path("bin"), name, "mode hosted\n");
        }
        std::fs::write(
            home.path("config.yaml"),
            format!("active_profile: default\nprofiles:\n  default:\n    api_key: {KEY}\n    base_url: \"http://127.0.0.1:9/api\"\n    default_model: anyrouter/auto\n"),
        )
        .unwrap();
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut c = Command::new(program);
        c.env_clear();
        common::keep_spawn_env(&mut c);
        c.env("HOME", self.path("user"))
            .env("ANYROUTER_HOME", &*self.dir)
            .env("ANYR_NO_UPDATE", "1")
            .env("ANYR_TELEMETRY", "0")
            .env("NO_COLOR", "1")
            .env("PATH", self.path("bin"))
            .stdin(Stdio::null());
        c
    }

    fn anyr(&self, args: &[&str]) -> (i32, String, String) {
        text(
            &self
                .command(env!("CARGO_BIN_EXE_anyr"))
                .args(args)
                .output()
                .unwrap(),
        )
    }

    fn settings(&self) -> PathBuf {
        self.path("user/.t3/userdata/settings.json")
    }

    fn write_settings(&self, body: &str) {
        std::fs::create_dir_all(self.settings().parent().unwrap()).unwrap();
        std::fs::write(self.settings(), body).unwrap();
    }
}

fn text(o: &Output) -> (i32, String, String) {
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

fn json_file(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

#[test]
fn acp_runs_the_adapter_with_a_clean_stdout_and_leaves_the_config_alone() {
    let h = Home::new("acp", &["claude", "codex", "claude-agent-acp", "codex-acp"]);
    let config = std::fs::read(h.path("config.yaml")).unwrap();
    let (code, out, err) = h.anyr(&["acp", "claude", "--model", "anyrouter/free", "--", "--x"]);
    // The exit code is the adapter's, and stdout holds only what it wrote.
    assert_eq!(code, 5, "{out}{err}");
    assert_eq!(err, "");
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.contains("args=--x model=anyrouter/free"), "{out}");
    assert!(out.contains(&format!("token={KEY}")), "{out}");
    let claude = format!("claude={}", h.path("bin").join("claude").display());
    if cfg!(windows) {
        // The extension is spelled as PATHEXT has it.
        let out = out.to_lowercase();
        assert!(
            out.contains(&format!("{}.exe", claude.to_lowercase())),
            "{out}"
        );
    } else {
        assert!(out.contains(&format!("{claude} ")), "{out}");
    }

    let (_, out, _) = h.anyr(&["acp", "codex"]);
    let sent = out
        .split("codex=")
        .nth(1)
        .unwrap()
        .split(" omit=")
        .next()
        .unwrap();
    let sent: Value = serde_json::from_str(sent).unwrap();
    assert_eq!(sent["model"], "anyrouter/auto");
    assert_eq!(
        sent["model_providers"]["anyrouter"]["base_url"],
        "http://127.0.0.1:9/api/v1"
    );
    assert!(!sent.to_string().contains(KEY), "{sent}");
    assert_eq!(std::fs::read(h.path("config.yaml")).unwrap(), config);
}

#[test]
fn acp_falls_back_to_a_pinned_npx_package_and_defaults_to_the_last_agent() {
    let h = Home::new("npx", &["codex", "npx", "opencode"]);
    let (_, out, err) = h.anyr(&["acp"]);
    assert!(
        out.contains("args=-y @agentclientprotocol/claude-agent-acp@"),
        "{out}{err}"
    );
    // Claude Code is missing here, so the adapter must bring its own.
    assert!(out.trim_end().ends_with("omit="), "{out}");
    let (_, out, _) = h.anyr(&["acp", "codex"]);
    assert!(
        out.contains("args=-y @agentclientprotocol/codex-acp@"),
        "{out}"
    );
    assert!(out.trim_end().ends_with("omit=optional"), "{out}");

    let config = std::fs::read_to_string(h.path("config.yaml")).unwrap();
    std::fs::write(
        h.path("config.yaml"),
        format!("last_tool: opencode\n{config}"),
    )
    .unwrap();
    let (_, out, _) = h.anyr(&["acp"]);
    assert!(out.contains(" args=acp "), "{out}");
    let (code, _, err) = h.anyr(&["acp", "goose"]);
    assert_eq!(code, 2);
    assert!(err.contains("claude|codex|opencode"), "{err}");
}

#[test]
fn a_hosted_agent_without_a_login_exits_3_instead_of_asking() {
    let h = Home::new("nokey", &["claude", "claude-agent-acp"]);
    std::fs::remove_file(h.path("config.yaml")).unwrap();
    for args in [&["acp", "claude"][..], &["__agent", "claude", "--", "-p"]] {
        // stdin stays open, as an app holds it: a read would hang here.
        let mut child = h
            .command(env!("CARGO_BIN_EXE_anyr"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take();
        let (code, out, err) = text(&child.wait_with_output().unwrap());
        drop(stdin);
        assert_eq!(
            (code, out.as_str()),
            (3, ""),
            "a prompt would break the protocol"
        );
        assert!(err.contains("login"), "{err}");
    }
    let (code, _, err) = h.anyr(&["t3", "--no-launch"]);
    if cfg!(windows) {
        // `anyr t3` is refused there; ACP is the supported path.
        assert!(err.contains("On Windows"), "{err}");
    } else {
        assert_eq!(code, 3, "{err}");
        assert!(!h.settings().exists());
    }
}

#[test]
fn the_wrapper_becomes_the_agent_and_passes_every_argument() {
    let h = Home::new("wrapper", &["claude"]);
    if cfg!(windows) {
        let (code, _, err) = h.anyr(&["t3", "--no-launch", "--model", "anyrouter/free"]);
        assert_ne!(code, 0);
        assert!(
            err.contains("On Windows") && err.contains("anyr acp claude"),
            "{err}"
        );
        return;
    }
    let (code, out, err) = h.anyr(&["t3", "--no-launch", "--model", "anyrouter/free"]);
    assert_eq!(code, 0, "{out}{err}");
    let settings = json_file(&h.settings());
    let binary = settings["providerInstances"]["anyr_claude"]["config"]["binaryPath"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(Path::new(&binary), h.path("bin/anyr-claude"));
    assert!(
        settings["providerInstances"]["anyr_codex"].is_null(),
        "codex is not installed"
    );
    // An app started from the desktop has a bare PATH.
    let child = h
        .command(&binary)
        .env("PATH", "/nowhere")
        .args(["auth", "status", "a b", "--model", "x", "--help"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let pid = child.id();
    let (code, out, err) = text(&child.wait_with_output().unwrap());
    assert_eq!((code, err.as_str()), (5, ""), "{out}");
    assert!(
        out.contains("args=auth status a b --model x --help model=anyrouter/free"),
        "{out}"
    );
    // The same process: a signal from the app reaches the agent.
    assert!(out.starts_with(&format!("pid={pid} ")), "{out} vs {pid}");
    let files = [binary.as_str(), h.settings().to_str().unwrap()]
        .map(|f| std::fs::read_to_string(f).unwrap());
    assert!(!files.concat().contains(KEY), "the key stays in the config");
}

#[test]
fn t3_setup_is_repeatable_keeps_the_users_entries_and_can_be_undone() {
    let h = Home::new("t3", &["claude", "codex"]);
    if cfg!(windows) {
        let (_, _, err) = h.anyr(&["t3", "--dry-run"]);
        assert!(err.contains("On Windows"), "{err}");
        return;
    }
    let mine = json!({
        "providerInstances": { "work": { "driver": "codex", "enabled": false } },
        "textGenerationModelSelection": { "instanceId": "work", "model": "gpt-6-luna" },
    });
    h.write_settings(&mine.to_string());

    let (_, out, _) = h.anyr(&["t3", "--dry-run"]);
    assert!(out.contains("Would set up"), "{out}");
    assert_eq!(json_file(&h.settings()), mine);

    let (code, out, err) = h.anyr(&["t3", "--no-launch"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        out.contains("(was work, gpt-6-luna)"),
        "a replaced choice is named: {out}"
    );
    let first = json_file(&h.settings());
    assert_eq!(
        first["providerInstances"]["work"],
        mine["providerInstances"]["work"]
    );
    assert!(first["providerInstances"]["anyr_codex"].is_object());

    let (_, out, _) = h.anyr(&["t3", "--json"]);
    let again: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(again["data"]["changed"], false, "{out}");
    assert_eq!(json_file(&h.settings()), first);

    let (code, out, err) = h.anyr(&["t3", "--remove"]);
    assert_eq!(code, 0, "{out}{err}");
    assert_eq!(json_file(&h.settings()), mine);
    for name in ["anyr-claude", "anyr-codex"] {
        assert!(!h.path("bin").join(name).exists(), "{name}");
    }
}

#[test]
fn a_plain_rerun_keeps_the_account_and_model_of_the_last_setup() {
    let h = Home::new("rerun", &["claude"]);
    if cfg!(windows) {
        let (_, _, err) = h.anyr(&["t3", "--no-launch"]);
        assert!(err.contains("On Windows"), "{err}");
        return;
    }
    let config = std::fs::read_to_string(h.path("config.yaml")).unwrap();
    std::fs::write(
        h.path("config.yaml"),
        format!("{config}  work:\n    api_key: sk-ar-v1-work0123456789abcdef\n    base_url: \"http://127.0.0.1:9/api\"\n"),
    )
    .unwrap();
    let (code, out, err) = h.anyr(&[
        "t3",
        "--no-launch",
        "--profile",
        "work",
        "--model",
        "anyrouter/free",
    ]);
    assert_eq!(code, 0, "{out}{err}");
    let (_, out, _) = h.anyr(&["t3", "--no-launch"]);
    assert!(out.contains("pick anyrouter/free under AnyRouter"), "{out}");
    let run = h.command(h.path("bin/anyr-claude")).output().unwrap();
    let (_, out, _) = text(&run);
    assert!(
        out.contains("model=anyrouter/free token=sk-ar-v1-work"),
        "billing moved to another account: {out}"
    );
}

#[test]
fn t3_never_overwrites_a_settings_file_it_cannot_read() {
    let h = Home::new("broken", &["claude"]);
    if cfg!(windows) {
        let (_, _, err) = h.anyr(&["t3", "--no-launch"]);
        assert!(err.contains("On Windows"), "{err}");
        return;
    }
    let body = "{ // T3 Code reads comments\n \"theme\": \"dark\", }";
    h.write_settings(body);
    for args in [&["t3", "--no-launch"][..], &["t3", "--remove"]] {
        let (code, _, err) = h.anyr(args);
        assert_eq!(code, 1, "{err}");
        assert!(err.contains("Nothing was changed"), "{err}");
        assert_eq!(std::fs::read_to_string(h.settings()).unwrap(), body);
    }
}

#[test]
fn t3_starts_the_installed_t3_with_its_own_arguments() {
    let h = Home::new("start", &["claude", "t3"]);
    if cfg!(windows) {
        let (_, _, err) = h.anyr(&["t3", "--", "--port", "4000"]);
        assert!(err.contains("On Windows"), "{err}");
        return;
    }
    let (code, out, err) = h.anyr(&["t3", "--", "--port", "4000"]);
    assert_eq!(code, 5, "{out}{err}");
    // T3 Code gets no AnyRouter variables: only the wrappers do.
    assert!(
        out.contains("args=--port 4000 model= token= claude="),
        "{out}"
    );
}

fn fresh(tag: &str) -> (common::TempDir, Command) {
    let dir = common::unique_temp_dir(&format!("anyr-hosted-{tag}"));
    std::fs::create_dir_all(dir.join("user")).unwrap();
    let mut c = Command::new(env!("CARGO_BIN_EXE_anyr"));
    c.env_clear();
    common::keep_spawn_env(&mut c);
    c.env("HOME", dir.join("user"))
        .env("ANYROUTER_HOME", &dir)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("ANYR_NO_CATALOG", "1")
        .env("NO_COLOR", "1")
        .env("PATH", dir.join("user"))
        .stdin(Stdio::null());
    (dir, c)
}

#[test]
fn acp_dry_run_accepts_yes_and_prints_the_gateway() {
    let (dir, mut c) = fresh("acp-yes");
    c.args(["acp", "--dry-run", "--yes", "--model", "anyrouter/free"])
        .env("ANYROUTER_API_KEY", KEY);
    let (code, out, err) = text(&c.output().unwrap());
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("https://anyrouter.dev"), "{out}");
    assert!(out.contains("=sk-ar-"), "{out}");
    assert!(!out.contains(KEY) && !err.contains(KEY), "{out}{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t3_dry_run_with_an_env_key_prints_the_endpoint() {
    let (dir, mut c) = fresh("t3-env");
    c.args(["t3", "--dry-run", "--yes", "--model", "anyrouter/free"])
        .env("ANYROUTER_API_KEY", KEY)
        .env(
            "ANYROUTER_BASE_URL",
            "https://user:s3cret@anyrouter.dev/api",
        );
    let (code, out, err) = text(&c.output().unwrap());
    if cfg!(windows) {
        assert!(err.contains("On Windows"), "{err}");
        assert!(!err.contains("Unknown flag"), "{err}");
        return;
    }
    assert_eq!(code, 0, "{out}{err}");
    assert!(out.contains("https://anyrouter.dev"), "{out}");
    assert!(out.contains("=sk-ar-"), "{out}");
    assert!(!out.contains("s3cret"), "{out}{err}");
    assert!(!out.contains(KEY) && !err.contains(KEY), "{out}{err}");
    assert!(!dir.join("user/.t3/userdata/settings.json").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t3_dry_run_without_a_key_still_asks_for_login() {
    let (dir, mut c) = fresh("t3-none");
    c.args(["t3", "--dry-run", "--yes", "--model", "anyrouter/free"]);
    let (code, _, err) = text(&c.output().unwrap());
    if cfg!(windows) {
        assert!(err.contains("On Windows"), "{err}");
        return;
    }
    assert_ne!(code, 0, "{err}");
    assert!(err.contains("login"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}
