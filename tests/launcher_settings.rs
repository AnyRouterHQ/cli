//! `anyr config get|set|unset launcher.*` and what a launch does with it.

mod common;

use std::process::{Command, Output, Stdio};

const KEY: &str = "sk-ar-v1-settingstest0123";

fn home(tag: &str) -> common::TempDir {
    let dir = common::unique_temp_dir(&format!("anyr-settings-{tag}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn anyr(home: &std::path::Path, args: &[&str]) -> Output {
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
    let unset = anyr(&h, &["config", "get", "launcher.codex.model"]);
    assert_eq!(
        (unset.status.code(), stdout(&unset)),
        (Some(1), String::new())
    );
    let set = anyr(
        &h,
        &["config", "set", "launcher.codex.model", "openai/gpt-5.5"],
    );
    assert_eq!(set.status.code(), Some(0));
    let got = anyr(&h, &["config", "get", "launcher.codex.model", "--json"]);
    let v: serde_json::Value = common::data(&stdout(&got));
    assert_eq!(v["value"], "openai/gpt-5.5");
    assert_eq!(
        anyr(&h, &["config", "unset", "launcher.codex.model"])
            .status
            .code(),
        Some(0)
    );
    assert_eq!(
        anyr(&h, &["config", "get", "launcher.codex.model"])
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
    anyr(&h, &["config", "set", "launcher.skills", "off"]);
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
    let v: serde_json::Value = common::data(&stdout(&view));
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
    anyr(&h, &["config", "set", "launcher.skills", "off"]);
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
    // WHY: the TypeScript CLI shares this file and writes codex keys; anyr
    // must neither crash on them nor drop them.
    for (tag, file, kept) in [
        (
            "codex-full",
            CODEX_FULL,
            vec!["command: /opt/codex/bin/codex"],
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
        let rows: serde_json::Value = common::data(&stdout(&agents));
        assert!(
            rows.as_array()
                .unwrap()
                .iter()
                .any(|r| r["id"] == "codex" && r["last"] == true),
            "{tag}: last_tool codex is the last agent again: {rows}"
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

const TWO_ACCOUNTS: &str = "\
active_profile: default
profiles:
  default:
    api_key: sk-ar-v1-defaultaaaaaaaaaa
    base_url: http://127.0.0.1:9/api
  work:
    api_key: sk-ar-v1-workbbbbbbbbbbbbb
    base_url: http://127.0.0.1:9/api
";

fn two_accounts(tag: &str) -> common::TempDir {
    let h = home(tag);
    std::fs::write(h.join("config.yaml"), TWO_ACCOUNTS).unwrap();
    h
}

fn dry_run(h: &std::path::Path, agent: &str) -> serde_json::Value {
    let out = anyr(h, &[agent, "--dry-run", "--json"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    common::data(&stdout(&out))
}

fn extra_body(plan: &serde_json::Value) -> serde_json::Value {
    plan["env"]["ANYROUTER_EXTRA_BODY"]
        .as_str()
        .map(|s| serde_json::from_str(s).unwrap())
        .unwrap_or(serde_json::Value::Null)
}

#[test]
fn account_key_picks_the_account_one_agent_signs_in_with() {
    let h = two_accounts("account");
    assert!(dry_run(&h, "grok")["key_masked"]
        .as_str()
        .unwrap()
        .contains("defau"));
    let set = anyr(&h, &["config", "set", "launcher.grok.account", "work"]);
    assert_eq!(set.status.code(), Some(0));
    assert!(dry_run(&h, "grok")["key_masked"]
        .as_str()
        .unwrap()
        .contains("workb"));
    // WHY: an override on one agent must not move the others.
    assert!(dry_run(&h, "opencode")["key_masked"]
        .as_str()
        .unwrap()
        .contains("defau"));
    assert_eq!(
        stdout(&anyr(&h, &["config", "get", "launcher.grok.account"])).trim(),
        "work"
    );

    let unset = anyr(&h, &["config", "unset", "launcher.grok.account"]);
    assert_eq!(unset.status.code(), Some(0));
    assert!(dry_run(&h, "grok")["key_masked"]
        .as_str()
        .unwrap()
        .contains("defau"));
    assert!(!std::fs::read_to_string(h.join("config.yaml"))
        .unwrap()
        .contains("agents:"));
}

#[test]
fn an_unknown_account_exits_2_and_changes_nothing() {
    let h = two_accounts("account-bad");
    let bad = anyr(&h, &["config", "set", "launcher.grok.account", "nope"]);
    assert_eq!(bad.status.code(), Some(2));
    let err = String::from_utf8_lossy(&bad.stderr);
    assert!(
        err.contains("nope") && err.contains("default, work"),
        "{err}"
    );
    assert_eq!(
        std::fs::read_to_string(h.join("config.yaml")).unwrap(),
        TWO_ACCOUNTS
    );
}

#[test]
fn routing_keys_put_the_same_fields_in_the_request_body_as_the_models_screen() {
    let h = two_accounts("routing");
    assert_eq!(extra_body(&dry_run(&h, "grok")), serde_json::Value::Null);
    for (key, body) in [
        (
            "exacto",
            serde_json::json!({"provider": {"sort": "exacto"}}),
        ),
        ("tools", serde_json::json!({"require_params": ["tools"]})),
        (
            "context_1m",
            serde_json::json!({"provider": {"min_context": 1_000_000}}),
        ),
    ] {
        let name = format!("launcher.grok.{key}");
        let set = anyr(&h, &["config", "set", &name, "true"]);
        assert_eq!(set.status.code(), Some(0), "{key}");
        assert_eq!(extra_body(&dry_run(&h, "grok")), body, "{key}");
        assert_eq!(stdout(&anyr(&h, &["config", "get", &name])).trim(), "true");
        let unset = anyr(&h, &["config", "unset", &name]);
        assert_eq!(unset.status.code(), Some(0), "{key}");
        assert_eq!(
            extra_body(&dry_run(&h, "grok")),
            serde_json::Value::Null,
            "{key}"
        );
        assert_eq!(
            anyr(&h, &["config", "get", &name]).status.code(),
            Some(1),
            "{key}"
        );
    }
    let bad = anyr(&h, &["config", "set", "launcher.grok.tools", "maybe"]);
    assert_eq!(bad.status.code(), Some(2));
}

#[test]
fn turning_a_routing_key_off_keeps_a_hand_written_value() {
    // WHY: `exacto false` must not erase `sort: price` the user wrote in the file.
    let h = home("routing-keep");
    std::fs::write(
        h.join("config.yaml"),
        "\
active_profile: default
profiles:
  default:
    api_key: sk-ar-v1-defaultaaaaaaaaaa
    base_url: http://127.0.0.1:9/api
agents:
  grok:
    provider:
      sort: price
    min_context: 500000
",
    )
    .unwrap();
    for key in ["exacto", "context_1m"] {
        let set = anyr(
            &h,
            &["config", "set", &format!("launcher.grok.{key}"), "false"],
        );
        assert_eq!(set.status.code(), Some(0), "{key}");
    }
    assert_eq!(
        extra_body(&dry_run(&h, "grok")),
        serde_json::json!({"provider": {"sort": "price", "min_context": 500_000}})
    );
}

fn combined(o: &Output) -> String {
    format!("{}{}", stdout(o), String::from_utf8_lossy(&o.stderr))
}

#[test]
fn a_model_set_for_an_agent_reads_back_and_unset_forgets_it() {
    // WHY: issue #434. `set` used to drop an explicit auto pin, so `get`
    // printed nothing and exited 1 with an empty error.
    for model in ["anyrouter/auto", "anyrouter/free", "openai/gpt-5-mini"] {
        let h = two_accounts("model-roundtrip");
        let set = anyr(&h, &["config", "set", "launcher.claude.model", model]);
        assert_eq!(set.status.code(), Some(0), "{model}: {}", combined(&set));
        let got = anyr(&h, &["config", "get", "launcher.claude.model"]);
        assert_eq!(got.status.code(), Some(0), "{model}: {}", combined(&got));
        assert!(
            combined(&got).contains(model),
            "{model}: {}",
            combined(&got)
        );

        let unset = anyr(&h, &["config", "unset", "launcher.claude.model"]);
        assert_eq!(unset.status.code(), Some(0), "{model}");
        let after = anyr(&h, &["config", "get", "launcher.claude.model"]);
        let text = combined(&after);
        assert_eq!(after.status.code(), Some(1), "{model}: {text}");
        assert!(!text.contains(model), "{model}: {text}");
        assert!(
            text.contains("launcher.claude.model is not set"),
            "an unset key explains itself: {text:?}"
        );
    }
}

#[test]
fn pinning_auto_launches_like_the_shared_auto_default() {
    let h = two_accounts("pin-auto");
    let before = dry_run(&h, "claude");
    let set = anyr(&h, &["config", "set", "launcher.claude.model", "auto"]);
    assert_eq!(set.status.code(), Some(0));
    assert_eq!(dry_run(&h, "claude"), before);
}

fn config_get_model(h: &std::path::Path, agent: &str) -> (Option<i32>, String) {
    let got = anyr(h, &["config", "get", &format!("launcher.{agent}.model")]);
    (got.status.code(), stdout(&got).trim().to_string())
}

#[test]
fn every_way_to_pick_auto_stores_what_config_set_stores() {
    // WHY: #434 follow-up. `models use` and a launch with --model used to turn
    // auto into "no pin", so the same pick read back differently than `config set`.
    let via_set = two_accounts("auto-set");
    assert_eq!(
        anyr(
            &via_set,
            &["config", "set", "launcher.claude.model", "auto"]
        )
        .status
        .code(),
        Some(0)
    );
    let want = config_get_model(&via_set, "claude");
    assert_eq!(want, (Some(0), "anyrouter/auto".to_string()));

    let via_models = two_accounts("auto-models");
    let used = anyr(
        &via_models,
        &["models", "use", "anyrouter/auto", "--agent", "claude"],
    );
    assert_eq!(used.status.code(), Some(0), "{}", combined(&used));
    assert_eq!(config_get_model(&via_models, "claude"), want);
}

#[cfg(unix)]
#[test]
fn a_launch_with_model_auto_pins_it_like_config_set() {
    let via_set = two_accounts("auto-set-2");
    anyr(
        &via_set,
        &["config", "set", "launcher.claude.model", "auto"],
    );
    let want = config_get_model(&via_set, "claude");
    let via_launch = two_accounts("auto-launch");
    use std::os::unix::fs::PermissionsExt;
    let agent = via_launch.join("agent.sh");
    std::fs::write(&agent, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let launched = anyr(
        &via_launch,
        &[
            "claude",
            "--model",
            "auto",
            "--yes",
            "--no-mcp",
            "--command-path",
            agent.to_str().unwrap(),
        ],
    );
    assert_eq!(launched.status.code(), Some(0), "{}", combined(&launched));
    assert_eq!(config_get_model(&via_launch, "claude"), want);
}

#[test]
fn fresh_home_round_trips_anyrouter_free_the_way_the_regression_does() {
    // The regression sets HOME and does not pre-seed a config or ANYROUTER_HOME.
    let dir = home("fresh-free");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_anyr"))
            .env("HOME", &dir)
            .env_remove("ANYROUTER_HOME")
            .env("ANYR_NO_UPDATE", "1")
            .env("ANYR_NO_CATALOG", "1")
            .env("NO_COLOR", "1")
            .env_remove("ANYROUTER_API_KEY")
            .args(args)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let set = run(&["config", "set", "launcher.claude.model", "anyrouter/free"]);
    assert_eq!(set.status.code(), Some(0), "{}", combined(&set));
    let got = run(&["config", "get", "launcher.claude.model"]);
    let text = combined(&got);
    assert_eq!(got.status.code(), Some(0), "{text}");
    assert!(text.contains("anyrouter/free"), "{text}");
    let unset = run(&["config", "unset", "launcher.claude.model"]);
    assert_eq!(unset.status.code(), Some(0), "{}", combined(&unset));
    let after = run(&["config", "get", "launcher.claude.model"]);
    let cleared = combined(&after);
    assert_eq!(after.status.code(), Some(1), "{cleared}");
    assert!(!cleared.contains("anyrouter/free"), "{cleared}");
}
