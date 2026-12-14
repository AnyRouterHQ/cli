//! Local-validation and ordering bugs found in 0.1.54: each test runs the
//! real binary with no gateway behind it, so a request would show as exit 8.

use std::process::{Command, Stdio};

const KEY: &str = "sk-ar-v1-testkey0123456789";
const DEAD: &str = "http://127.0.0.1:1";

fn anyr(home: &std::path::Path, args: &[&str], envs: &[(&str, &str)]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_anyr"))
        .env("ANYR_NO_UPDATE", "1")
        .env("NO_COLOR", "1")
        .env_remove("ANYROUTER_API_KEY")
        .env_remove("ANYROUTER_MANAGEMENT_KEY")
        .env("ANYROUTER_HOME", home)
        .env("PATH", "/nonexistent")
        .envs(envs.iter().copied())
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("spawn anyr");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn home(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("anyr-cli-bugs-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_config_with_no_accounts_still_reads_as_signed_out() {
    // WHY: `anyr telemetry off` writes config.yaml with no profiles; scripts
    // that branch on exit 3 must not see exit 1.
    let h = home("empty-profiles");
    std::fs::write(
        h.join("config.yaml"),
        "active_profile: default\ntelemetry: false\nprofiles: {}\n",
    )
    .unwrap();
    for args in [
        &["whoami", "--json"][..],
        &["keys", "list", "--json"],
        &["auth", "token", "--json"],
    ] {
        let (code, out, err) = anyr(&h, args, &[]);
        assert_eq!(code, 3, "{args:?}: {out}{err}");
        assert!(out.contains("not_signed_in"), "{args:?}: {out}");
    }
}

#[test]
fn bad_local_input_exits_2_before_any_request() {
    let h = home("usage");
    let env = [("ANYROUTER_API_KEY", KEY), ("ANYROUTER_BASE_URL", DEAD)];
    for args in [
        &[
            "decision",
            "--model",
            "a/b",
            "--state",
            "x",
            "--questions",
            "{bad json",
            "--json",
        ][..],
        &["decision", "--json"],
        &["upgrade", "--check", "--channel", "nightly"],
        &["models", "use", "--json"],
    ] {
        let (code, out, err) = anyr(&h, args, &env);
        assert_eq!(code, 2, "{args:?}: {out}{err}");
    }
}

#[test]
fn global_flags_may_lead_and_version_has_the_usual_spellings() {
    let h = home("global");
    let (code, out, err) = anyr(&h, &["--json", "whoami"], &[]);
    assert_eq!(code, 3, "{out}{err}");
    assert!(out.contains("not_signed_in"), "{out}");
    for args in [&["-V"][..], &["version"], &["--version"]] {
        let (code, out, err) = anyr(&h, args, &[]);
        assert_eq!(code, 0, "{args:?}: {out}{err}");
        assert!(out.starts_with("0.1."), "{args:?}: {out}");
    }
    let (code, _, err) = anyr(&h, &["--bogus"], &[]);
    assert_eq!(code, 2);
    assert!(err.contains("unknown flag"), "{err}");
}

#[test]
fn a_missing_agent_ends_the_launch_before_the_mcp_lookup() {
    let h = home("agent");
    let env = [("ANYROUTER_API_KEY", KEY), ("ANYROUTER_BASE_URL", DEAD)];
    let (code, _, err) = anyr(&h, &["codex", "--ok"], &env);
    assert_eq!(code, 7, "{err}");
    assert!(!err.contains("MCP"), "no gateway lookup first: {err}");
}

#[test]
fn the_management_key_hint_holds_the_whole_next_step() {
    let h = home("presets");
    let (code, out, err) = anyr(&h, &["presets", "show", "x", "--json"], &[]);
    assert_eq!(code, 3, "{out}{err}");
    let v: serde_json::Value = serde_json::from_str(out.trim()).unwrap();
    let hint = v["error"]["hint"].as_str().unwrap();
    assert!(hint.contains("export ANYROUTER_MANAGEMENT_KEY"), "{hint}");
    assert!(!v["error"]["message"].as_str().unwrap().contains("export"));
}

#[test]
fn dry_run_prints_one_env_variable_per_line_and_agents_align() {
    let h = home("render");
    let (code, out, err) = anyr(
        &h,
        &["claude", "--dry-run"],
        &[("ANYROUTER_API_KEY", KEY), ("ANYROUTER_BASE_URL", DEAD)],
    );
    assert_eq!(code, 0, "{out}{err}");
    for line in out
        .lines()
        .skip_while(|l| *l != "env:")
        .skip(1)
        .take_while(|l| !l.starts_with("mcp:"))
    {
        assert!(line.contains('='), "stray continuation line: {line}");
    }
    let (code, out, _) = anyr(&h, &["agents", "list"], &[]);
    assert_eq!(code, 0);
    let cols: Vec<usize> = out.lines().filter_map(|l| l.find("key_source")).collect();
    assert!(cols.windows(2).all(|w| w[0] == w[1]), "{out}");
}
