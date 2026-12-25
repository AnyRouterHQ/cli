//! Keys this build does not read, such as ones the TypeScript CLI writes into
//! config.yaml, survive every rewrite of the file.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

mod common;

const KEY: &str = "sk-ar-v1-unknownkeys0123456789ab";

const SEED: &str = "\
active_profile: default
last_tool: codex
ts_only_field: keep-me
ts_version: \"3\"
ts_flag: true
ts_settings:
  theme: dark
  retries: 4
  inner:
    depth: 2
update:
  auto: false
  ts_interval: 7
mcp:
  auto: true
  ts_mcp_note: kept
team:
  think: t/shared
  ts_team_note: kept too
skills: /srv/plugin
profiles:
  default:
    api_key: sk-ar-v1-oldoldoldoldold0123456789
    ts_profile_field: still-here
    ts_profile_map:
      a: 1
agents:
  claude:
    default_model: z-ai/glm-4.7
    code: c/own
    ts_agent_field: agent-extra
    provider:
      sort: exacto
      ts_provider_field: provider-extra
";

/// Each of these lines is in the file, byte for byte, after every step.
const KEPT: &[&str] = &[
    "ts_only_field: keep-me",
    "ts_version: \"3\"",
    "ts_flag: true",
    "ts_settings:",
    "  theme: dark",
    "  retries: 4",
    "  inner:",
    "    depth: 2",
    "  ts_interval: 7",
    "  ts_mcp_note: kept",
    "  think: t/shared",
    "  ts_team_note: kept too",
    "skills: /srv/plugin",
    "    code: c/own",
    "    ts_profile_field: still-here",
    "    ts_profile_map:",
    "      a: 1",
    "    ts_agent_field: agent-extra",
    "      ts_provider_field: provider-extra",
];

fn anyr(home: &Path, args: &[&str], stdin: Option<&str>) -> (i32, String) {
    anyr_env(home, args, stdin, &[])
}

fn anyr_env(
    home: &Path,
    args: &[&str],
    stdin: Option<&str>,
    envs: &[(&str, &Path)],
) -> (i32, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    cmd.envs(envs.iter().copied())
        .env_remove("ANYROUTER_API_KEY")
        .env_remove("ANYROUTER_PROFILE")
        .env("HOME", home)
        .env("ANYROUTER_HOME", home)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .env("ANYR_TELEMETRY", "0")
        .env("NO_COLOR", "1")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let out = match stdin {
        None => cmd.stdin(Stdio::null()).output().unwrap(),
        Some(input) => {
            let mut child = cmd.stdin(Stdio::piped()).spawn().unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(input.as_bytes())
                .unwrap();
            child.wait_with_output().unwrap()
        }
    };
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.code().unwrap_or(-1), said)
}

fn stub_agent(home: &Path) -> std::path::PathBuf {
    #[cfg(windows)]
    let (path, body) = (home.join("stub.cmd"), "@echo off\r\nexit /b 0\r\n");
    #[cfg(not(windows))]
    let (path, body) = (home.join("stub.sh"), "#!/bin/sh\nexit 0\n");
    std::fs::write(&path, body).unwrap();
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    path
}

fn assert_kept(home: &Path, step: &str) -> String {
    let cfg = std::fs::read_to_string(home.join("config.yaml")).unwrap();
    let lines: Vec<&str> = cfg.lines().collect();
    for want in KEPT {
        assert!(
            lines.contains(want),
            "after {step}, config.yaml lost {want:?}:\n{cfg}"
        );
    }
    cfg
}

#[test]
fn keys_anyr_does_not_read_survive_set_launch_and_login() {
    let home = common::unique_temp_dir("anyr-unknown-keys");
    std::fs::write(home.join("config.yaml"), SEED).unwrap();

    let (code, said) = anyr(
        &home,
        &["config", "set", "launcher.opencode.model", "z/glm"],
        None,
    );
    assert_eq!(code, 0, "{said}");
    assert_kept(&home, "config set");

    let (code, said) = anyr(&home, &["claude", "--dry-run"], None);
    assert_eq!(code, 0, "{said}");
    assert_kept(&home, "launch --dry-run");

    // A launch writes last_tool on top of what is there. The agent is a stub
    // that exits at once.
    let stub = stub_agent(&home);
    let (code, said) = anyr_env(
        &home,
        &["claude", "--yes"],
        None,
        &[("ANYROUTER_CLAUDE_PATH", &stub)],
    );
    assert_eq!(code, 0, "{said}");
    let cfg = assert_kept(&home, "launch");
    assert!(cfg.contains("last_tool: claude"), "{cfg}");

    let base = common::serve_routes(vec![(
        "/api/v1/credits",
        200,
        r#"{"data":{"total_credits":10,"total_usage":1}}"#.into(),
    )]);
    let (code, said) = anyr(
        &home,
        &["login", "--key-stdin", "--base-url", &base],
        Some(&format!("{KEY}\n")),
    );
    assert_eq!(code, 0, "{said}");
    let cfg = assert_kept(&home, "login");
    assert!(cfg.contains(KEY), "login must store the new key:\n{cfg}");
}
