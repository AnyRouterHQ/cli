//! `anyr claude` with a model team and a skills directory, up to the argv and
//! environment the agent gets. A stand-in agent records both.
#![cfg(unix)]

mod common;
use common::{unique_temp_dir, KEY};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

const TEAM: &str = "team:\n  think: t/think\n  fast: anyrouter/free\n";

/// `anyr <agent> --model m/main <args>` with `config` as the config file. The
/// agent writes its argv, one per line, and its environment under `$D`.
fn launch(dir: &Path, agent: &str, config: &str, args: &[&str]) -> Output {
    let bin = dir.join("agent");
    let script = format!(
        "#!/bin/sh\nD=\"{}\"\nprintf '%s\\n' \"$@\" > \"$D/argv\"\nprintf '%s\\n' \"$ANTHROPIC_DEFAULT_OPUS_MODEL $ANTHROPIC_DEFAULT_SONNET_MODEL $ANTHROPIC_DEFAULT_HAIKU_MODEL\" > \"$D/slots\"\nfor a in \"$@\"; do case \"$a\" in --plugin-dir=*) cp -r \"${{a#*=}}\" \"$D/plugin-seen\";; esac; done\n",
        dir.display()
    );
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join("config.yaml"), config).unwrap();
    Command::new(env!("CARGO_BIN_EXE_anyr"))
        .args([agent, "--model", "m/main", "--key", KEY])
        .args(args)
        .env("ANYR_NO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env("ANYROUTER_HOME", dir)
        .env("HOME", dir)
        .env("CLAUDE_CONFIG_DIR", dir.join("claude"))
        .env("ANYROUTER_CLAUDE_PATH", &bin)
        .env("ANYROUTER_CODEX_PATH", &bin)
        .env("ANYROUTER_BASE_URL", "http://127.0.0.1:9/api")
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

fn stdout(out: &Output) -> String {
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn without_a_team_nothing_is_added_and_tier_keys_only_fill_their_slot() {
    let dir = unique_temp_dir("anyr-team-none");
    let config = "active_profile: default\nprofiles:\n  default:\n    claude_opus: o/tier\n";
    stdout(&launch(&dir, "claude", config, &["--no-mcp", "-p", "hi"]));
    let argv = read(&dir, "argv");
    for flag in [
        "--agents",
        "--settings",
        "--append-system-prompt",
        "--plugin-dir",
    ] {
        assert!(!argv.contains(flag), "{argv}");
    }
    assert!(read(&dir, "slots").starts_with("o/tier m/main"));
}

#[test]
fn a_set_role_fills_its_slot_over_the_main_model_and_is_not_saved() {
    let dir = unique_temp_dir("anyr-team-slots");
    stdout(&launch(&dir, "claude", TEAM, &["--code", "c/flag"]));
    assert_eq!(read(&dir, "slots").trim(), "t/think c/flag anyrouter/free");
    let argv = read(&dir, "argv");
    for name in ["anyr-think", "anyr-code", "anyr-fast", "modelPicker"] {
        assert!(argv.contains(name), "{name}: {argv}");
    }
    // WHY: a role flag is for one launch, and a role is not a tier setting.
    let config = read(&dir, "config.yaml");
    assert!(
        !config.contains("c/flag") && !config.contains("claude_opus"),
        "{config}"
    );
    assert!(config.contains(TEAM), "{config}");
}

#[test]
fn a_dry_run_shows_the_team_and_writes_nothing() {
    let dir = unique_temp_dir("anyr-team-dry");
    let file = dir.join("mine.json");
    std::fs::write(&file, r#"{"env":{"SECRET":"hunter2"}}"#).unwrap();
    let args = [
        "--no-mcp",
        "--dry-run",
        "--settings",
        file.to_str().unwrap(),
    ];
    let out = stdout(&launch(&dir, "claude", TEAM, &args));
    assert!(
        out.ends_with(
            "anyr: main m/main · think t/think · fast anyrouter/free\nanyr: /model switches\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("anyr-think") && !out.contains("hunter2"),
        "{out}"
    );
    assert!(!dir.join("run").exists());
    let args = ["--no-mcp", "--dry-run", "--json"];
    let plan = common::data(&stdout(&launch(&dir, "claude", TEAM, &args)));
    assert_eq!(plan["banner"][1], "anyr: /model switches", "{plan}");
}

#[test]
fn a_merged_settings_file_lives_only_as_long_as_the_agent() {
    let dir = unique_temp_dir("anyr-team-file");
    let file = dir.join("mine.json");
    std::fs::write(&file, r#"{"env":{"SECRET":"hunter2"}}"#).unwrap();
    let args = ["--settings", file.to_str().unwrap()];
    stdout(&launch(&dir, "claude", TEAM, &args));
    let argv = read(&dir, "argv");
    assert!(!argv.contains("hunter2"), "{argv}");
    let path = argv
        .lines()
        .find_map(|a| a.strip_prefix("--settings="))
        .unwrap();
    assert!(path.starts_with(dir.join("run").to_str().unwrap()));
    assert!(!Path::new(path).exists(), "{path} was left behind");
}

/// An invented plugin: one skill, and its own MCP servers in both places.
fn plugin(dir: &Path) -> std::path::PathBuf {
    let plugin = dir.join("my-plugin");
    std::fs::create_dir_all(plugin.join("skills/hello")).unwrap();
    std::fs::create_dir_all(plugin.join(".claude-plugin")).unwrap();
    let write = |name: &str, text: &str| std::fs::write(plugin.join(name), text).unwrap();
    write("skills/hello/SKILL.md", "Say hello.\n");
    write(".mcp.json", r#"{"mcpServers":{"x":{"url":"http://x"}}}"#);
    write(
        ".claude-plugin/plugin.json",
        r#"{"name":"mine","mcpServers":{"y":{"url":"http://y"}}}"#,
    );
    plugin
}

#[test]
fn a_skills_directory_loads_without_its_mcp_servers() {
    let dir = unique_temp_dir("anyr-team-skills");
    let plugin = plugin(&dir);
    let config = format!("skills: {}\n", plugin.display());
    stdout(&launch(&dir, "claude", &config, &[]));
    let seen = dir.join("plugin-seen");
    assert!(seen.join("skills/hello/SKILL.md").is_file());
    // WHY: the launch wires the gateway already; two copies list every tool twice.
    assert!(!seen.join(".mcp.json").exists());
    let manifest = read(&seen, ".claude-plugin/plugin.json");
    assert_eq!(manifest, r#"{"name":"mine"}"#);
    assert!(plugin.join(".mcp.json").exists(), "the source is untouched");

    let dry = |config: &str, extra: &[&str]| {
        let mut args = vec!["--no-mcp", "--dry-run"];
        args.extend(extra);
        stdout(&launch(&dir, "claude", config, &args))
    };
    assert!(dry(&config, &[]).ends_with("anyr: /model switches · 1 skill\n"));
    for (config, extra) in [
        ("skills: off\n", &[][..]),
        ("skills: /no/such/dir\n", &[]),
        (config.as_str(), &["--skills-off"]),
    ] {
        let out = dry(config, extra);
        assert!(
            !out.contains("--plugin-dir") && !out.contains("anyr: "),
            "{out}"
        );
    }
}

#[test]
fn a_shared_team_does_not_change_an_agent_that_cannot_run_one() {
    let dir = unique_temp_dir("anyr-team-codex");
    let with = stdout(&launch(&dir, "codex", TEAM, &["--no-mcp", "--dry-run"]));
    let without = stdout(&launch(&dir, "codex", "", &["--no-mcp", "--dry-run"]));
    assert_eq!(with, without);
}
