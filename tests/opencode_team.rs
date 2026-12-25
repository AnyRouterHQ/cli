//! `anyr opencode` and `anyr kilo` list every model the account can use and
//! give each team role its own subagent, through the environment alone.
#![cfg(unix)]

mod common;
use common::{serve_routes, unique_temp_dir, KEY};
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

const AGENTS: [(&str, &str); 2] = [
    ("opencode", ".config/opencode/opencode.json"),
    ("kilo", ".config/kilo/kilo.json"),
];
const OWN: &str = r#"{"agent":{"mine":{"model":"own/m"}}}"#;

/// The argv, and the config the agent reads from its environment.
fn launch(dir: &Path, agent: &str, base: &str, config: &str, args: &[&str]) -> (String, Value) {
    let bin = dir.join("agent");
    let script = "#!/bin/sh\n[ \"$1\" = --version ] && echo 1.19.6 && exit\necho \"$@\"\nprintf '%s\\n' \"$OPENCODE_CONFIG_CONTENT$KILO_CONFIG_CONTENT\"\n";
    std::fs::write(&bin, script).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(dir.join("anyr")).unwrap();
    std::fs::write(dir.join("anyr/config.yaml"), config).unwrap();
    for (_, own) in AGENTS {
        std::fs::create_dir_all(dir.join(own).parent().unwrap()).unwrap();
        std::fs::write(dir.join(own), OWN).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .args([agent, "--model", "m/main", "--key", KEY, "--no-mcp"])
        .args(["--command-path", bin.to_str().unwrap()])
        .args(args)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_PREFLIGHT", "1")
        .env("ANYROUTER_HOME", dir.join("anyr"))
        .env("ANYROUTER_BASE_URL", base)
        .env("HOME", dir)
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    assert!(out.status.success(), "{agent}: {out:?}");
    for (_, own) in AGENTS {
        assert_eq!(std::fs::read_to_string(dir.join(own)).unwrap(), OWN);
    }
    let out = String::from_utf8(out.stdout).unwrap();
    let (argv, config) = out.split_once('\n').unwrap();
    (argv.to_string(), serde_json::from_str(config).unwrap())
}

fn gateway() -> String {
    let rows = json!({ "data": [
        { "id": "a/routable", "capabilities": ["chat"], "context_length": 128_000,
          "top_provider": { "max_completion_tokens": 8_192 } },
        { "id": "m/main", "capabilities": ["chat"], "context_length": 64_000 },
        { "id": "b/blocked", "capabilities": ["chat"], "can_route": false },
        { "id": "e/embed", "capabilities": ["embedding"] },
    ]});
    serve_routes(vec![(
        "/api/v1/models?privacy=0&sort=usage",
        200,
        rows.to_string(),
    )])
}

#[test]
fn every_usable_chat_model_is_listed_with_its_limits() {
    for (agent, _) in AGENTS {
        let dir = unique_temp_dir(&format!("anyr-{agent}-models"));
        let (_, config) = launch(&dir, agent, &gateway(), "", &[]);
        assert_eq!(config["model"], "anyrouter/m/main");
        assert_eq!(
            config["provider"]["anyrouter"]["models"],
            json!({
                "a/routable": { "name": "a/routable", "limit": { "context": 128_000, "output": 8_192 } },
                // WHY: a limit with only one of its two fields fails the
                // agent's whole config, and the launch with it.
                "m/main": { "name": "m/main", "limit": { "context": 64_000, "output": 0 } },
            }),
            "{agent}"
        );
        // WHY: without a team the agent's own choice of subagents stays.
        assert!(config["agent"].is_null() && config["small_model"].is_null());
    }
}

#[test]
fn a_team_becomes_subagents_and_the_agents_own_role_wins() {
    for (agent, _) in AGENTS {
        let dir = unique_temp_dir(&format!("anyr-{agent}-team"));
        let saved = format!(
            "team:\n  think: t/shared\n  fast: anyrouter/free\nagents:\n  {agent}:\n    think: t/own\n"
        );
        // The list is unavailable: the team must still be selectable.
        let (argv, config) = launch(
            &dir,
            agent,
            "http://127.0.0.1:9/api",
            &saved,
            &["--code", "c/flag"],
        );
        for (role, id) in [
            ("think", "t/own"),
            ("code", "c/flag"),
            ("fast", "anyrouter/free"),
        ] {
            let subagent = &config["agent"][format!("anyr-{role}")];
            assert_eq!(
                subagent["model"],
                format!("anyrouter/{id}"),
                "{agent} {role}"
            );
            assert_eq!(subagent["mode"], "subagent");
            assert!(config["provider"]["anyrouter"]["models"][id].is_object());
        }
        assert_eq!(config["model"], "anyrouter/m/main");
        assert_eq!(config["small_model"], "anyrouter/anyrouter/free");
        // WHY: Claude Code's flags would stop these agents from starting.
        assert!(!argv.contains("--agents") && !argv.contains("--settings"));
    }
}
