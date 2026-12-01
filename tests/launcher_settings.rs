//! `anyr config get|set|unset launcher.*` and what a launch does with it.

use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

const KEY: &str = "sk-ar-v1-settingstest0123";

fn home(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("anyr-settings-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn anyr(home: &PathBuf, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYROUTER_HOME", home)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .env("NO_COLOR", "1")
        .env_remove("ANYROUTER_API_KEY")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn stdout(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

#[test]
fn set_get_unset_round_trip_with_scriptable_exit_codes() {
    let h = home("roundtrip");
    let unset = anyr(&h, &["config", "get", "launcher.opencode.model"]);
    assert_eq!(
        (unset.status.code(), stdout(&unset)),
        (Some(1), String::new())
    );
    let set = anyr(
        &h,
        &["config", "set", "launcher.opencode.model", "openai/gpt-5.5"],
    );
    assert_eq!(set.status.code(), Some(0));
    let got = anyr(&h, &["config", "get", "launcher.opencode.model", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&got)).unwrap();
    assert_eq!(v["value"], "openai/gpt-5.5");
    assert_eq!(
        anyr(&h, &["config", "unset", "launcher.opencode.model"])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        anyr(&h, &["config", "get", "launcher.opencode.model"])
            .status
            .code(),
        Some(1)
    );
    let bad = anyr(&h, &["config", "get", "launcher.vim.model"]);
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("agents: claude"));
}

#[test]
fn per_agent_args_and_model_shape_the_launch() {
    let h = home("launch");
    anyr(
        &h,
        &[
            "config",
            "set",
            "launcher.claude.model",
            "minimax/minimax-m3.1-flash",
        ],
    );
    anyr(
        &h,
        &[
            "config",
            "set",
            "launcher.claude.args",
            "--",
            "--verbose --add-dir /srv",
        ],
    );
    let dry = anyr(&h, &["claude", "--dry-run", "--key", KEY, "--", "--resume"]);
    let out = stdout(&dry);
    assert_eq!(dry.status.code(), Some(0), "{out}");
    assert!(
        out.contains(r#"args: ["--verbose","--add-dir","/srv","--resume"]"#),
        "saved args first, the user's own last:\n{out}"
    );
    assert!(
        out.contains("ANTHROPIC_MODEL=minimax/minimax-m3.1-flash"),
        "{out}"
    );
    let ordered = anyr(
        &h,
        &[
            "claude",
            "--dry-run",
            "--yolo",
            "--key",
            KEY,
            "--",
            "--resume",
        ],
    );
    let out = stdout(&ordered);
    assert!(
        out.contains(
            r#"args: ["--dangerously-skip-permissions","--verbose","--add-dir","/srv","--resume"]"#
        ),
        "portable switches, then saved args, then the user's own:\n{out}"
    );
    let view = anyr(&h, &["config", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&stdout(&view)).unwrap();
    let claude = &v["launcher"]["agents"]["claude"];
    assert_eq!(claude["model_source"], "agent");
    assert_eq!(
        claude["args"],
        serde_json::json!(["--verbose", "--add-dir", "/srv"])
    );
    assert!(
        v.get("claude_haiku").is_none(),
        "tiers live under launcher.claude"
    );
}

#[test]
fn saved_args_come_before_a_delegated_task() {
    let h = home("delegate");
    anyr(
        &h,
        &["config", "set", "launcher.claude.args", "--", "--verbose"],
    );
    let out = anyr(
        &h,
        &[
            "delegate",
            "--to",
            "claude",
            "fix the bug",
            "--dry-run",
            "--yes",
            "--base-url",
            "http://127.0.0.1:9/api",
            "--key",
            KEY,
        ],
    );
    let text = stdout(&out);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(
        text.contains(r#"args: ["--verbose","-p","fix the bug"]"#),
        "saved args, then the headless task:\n{text}"
    );
}

const CODEX_FULL: &str = "\
active_profile: default
last_tool: codex
profiles:
  default:
    api_key: sk-ar-v1-settingstest0123
    default_tool: codex
agents:
  codex:
    default_model: openai/gpt-5.5
tools:
  codex:
    command: /opt/codex/bin/codex
    base_url_env: OPENAI_BASE_URL
    auth_env: OPENAI_API_KEY
    base_suffix: /v1
";

const CODEX_COMMAND_ONLY: &str = "\
active_profile: default
last_tool: codex
profiles:
  default:
    api_key: sk-ar-v1-settingstest0123
    default_tool: codex
agents:
  codex:
    default_model: openai/gpt-5.5
tools:
  codex:
    command: /opt/codex/bin/codex
";

#[test]
fn codex_keys_from_another_cli_are_read_and_written_back_unchanged() {
    // WHY: the TypeScript CLI shares this file and still knows codex. anyr no
    // longer launches it, but must neither crash on its keys nor drop them.
    for (tag, file, kept) in [
        (
            "codex-full",
            CODEX_FULL,
            vec![
                "command: /opt/codex/bin/codex",
                "base_url_env: OPENAI_BASE_URL",
                "auth_env: OPENAI_API_KEY",
                "base_suffix: /v1",
            ],
        ),
        (
            "codex-command",
            CODEX_COMMAND_ONLY,
            vec!["command: /opt/codex/bin/codex"],
        ),
    ] {
        let h = home(tag);
        let path = h.join("config.yaml");
        std::fs::write(&path, file).unwrap();

        let get = anyr(&h, &["config", "get", "launcher.claude.model", "--json"]);
        assert!(
            get.status.success(),
            "{tag}: {}",
            String::from_utf8_lossy(&get.stderr)
        );
        let menu = anyr(&h, &["menu"]);
        assert!(
            menu.status.success(),
            "{tag}: {}",
            String::from_utf8_lossy(&menu.stderr)
        );
        let agents = anyr(&h, &["agents", "list", "--json"]);
        assert!(agents.status.success(), "{tag}");
        let rows: serde_json::Value = serde_json::from_str(&stdout(&agents)).unwrap();
        assert!(
            rows.as_array().unwrap().iter().all(|r| r["last"] == false),
            "{tag}: a saved id anyr does not launch is no preference: {rows}"
        );

        let set = anyr(&h, &["config", "set", "update.auto", "false"]);
        assert!(
            set.status.success(),
            "{tag}: {}",
            String::from_utf8_lossy(&set.stderr)
        );
        let after = std::fs::read_to_string(&path).unwrap();
        for line in [
            "last_tool: codex",
            "default_tool: codex",
            "default_model: openai/gpt-5.5",
        ] {
            assert!(after.contains(line), "{tag}: lost `{line}`:\n{after}");
        }
        assert!(after.contains("agents:\n  codex:"), "{tag}:\n{after}");
        assert!(after.contains("tools:"), "{tag}:\n{after}");
        for line in kept {
            assert!(after.contains(line), "{tag}: lost `{line}`:\n{after}");
        }
    }
}
