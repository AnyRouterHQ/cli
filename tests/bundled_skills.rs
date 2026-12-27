//! AnyRouter's own skills reach every agent that can take them for one launch,
//! beside the user's, and nothing of the user's changes. A stand-in agent
//! looks for them where the real one does.

mod common;
use common::{unique_temp_dir, KEY};
use std::path::Path;
use std::process::Command;

const USER_FILES: [(&str, &str); 7] = [
    (".claude/settings.json", r#"{"model":"opus"}"#),
    (".config/opencode/opencode.json", r#"{"theme":"mine"}"#),
    (".config/kilo/kilo.json", r#"{"theme":"mine"}"#),
    (
        ".config/crush/crush.json",
        r#"{"options":{"skills_paths":["/own"]}}"#,
    ),
    (".grok/config.toml", "[skills]\npaths = [\n  \"/own\",\n]\n"),
    (".grok/skills/own/SKILL.md", "mine"),
    (".pi/agent/settings.json", r#"{"theme":"mine"}"#),
];

/// The skill directories `anyr <agent> <args>` hands over.
fn found(dir: &Path, agent: &str, args: &[&str], env: &[(&str, &str)]) -> Vec<String> {
    let home = dir.join("home");
    for (rel, body) in USER_FILES {
        let path = home.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    let bin = common::install_agent(dir, "agent", "mode skills\n");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_anyr"));
    for name in ["CLAUDE_CONFIG_DIR", "XDG_CONFIG_HOME", "GROK_HOME"] {
        cmd.env_remove(name);
    }
    let out = cmd
        .args([agent, "--model", "m/main", "--key", KEY, "--no-mcp"])
        .args(["--command-path", bin.to_str().unwrap()])
        .args(args)
        .env("ANYR_NO_UPDATE", "1")
        .env("ANYR_NO_CATALOG", "1")
        .env("ANYROUTER_HOME", dir.join("anyr"))
        .env("ANYROUTER_BASE_URL", "http://127.0.0.1:9/api")
        .env("HOME", &home)
        .env("FAKE", agent)
        .env("FAKE_VERSION", "1.19.6")
        .envs(env.iter().copied())
        .output()
        .unwrap();
    assert!(out.status.success(), "{agent}: {out:?}");
    for (rel, body) in USER_FILES {
        let now = std::fs::read_to_string(home.join(rel)).unwrap();
        assert_eq!(now, body, "{agent} changed the user's {rel}");
    }
    let own = std::fs::read_dir(home.join(".grok/skills")).unwrap();
    assert_eq!(own.count(), 1, "{agent} wrote to the user's Grok skills");
    let out = String::from_utf8(out.stdout).unwrap();
    out.split_terminator('\n')
        .filter(|line| !line.is_empty())
        .map(slashes)
        .collect()
}

/// Windows takes both separators, and a path may hold either. In Grok's TOML
/// each backslash is written twice.
fn slashes(path: &str) -> String {
    if cfg!(windows) {
        path.replace("\\\\", "/").replace('\\', "/")
    } else {
        path.to_string()
    }
}

const AGENTS: [&str; 6] = ["claude", "opencode", "kilo", "pi", "grok", "crush"];

#[test]
fn every_agent_that_can_gets_the_skills_for_one_launch() {
    for agent in AGENTS {
        let dir = unique_temp_dir(&format!("anyr-skills-{agent}"));
        let own = slashes(dir.join("anyr/bundled/anyr/skills").to_str().unwrap());
        // WHY: the second launch must not add them twice.
        for _ in 0..2 {
            let mut seen = found(&dir, agent, &[], &[]);
            // WHY: a replaced list would take the user's own skills away.
            if matches!(agent, "grok" | "crush") {
                assert!(seen.contains(&"/own".to_string()), "{agent}: {seen:?}");
                seen.retain(|path| path != "/own");
            }
            assert_eq!(seen, [own.as_str()], "{agent}");
        }
        assert!(Path::new(&own).join("anyrouter/SKILL.md").is_file());
        let seen = found(&dir, agent, &["--no-skills"], &[]);
        assert!(!seen.contains(&own), "{agent} with --no-skills: {seen:?}");
    }
}

#[test]
fn opencode_2_gets_them_beside_its_config_directory_not_instead_of_it() {
    let dir = unique_temp_dir("anyr-skills-oc2");
    let own = slashes(dir.join("anyr/bundled/anyr/skills").to_str().unwrap());
    let theirs = ("OPENCODE_CONFIG_DIR", "/their/dir");
    let v2 = [("FAKE_VERSION", "2.6.7"), theirs];
    assert_eq!(
        found(&dir, "opencode", &[], &v2),
        ["/their/dir/skills", own.as_str()]
    );
}

#[test]
fn a_directory_or_plugin_of_the_users_wins_over_the_bundled_skills() {
    let dir = unique_temp_dir("anyr-skills-own");
    let theirs = ("KILO_CONFIG_DIR", "/their/dir");
    assert_eq!(found(&dir, "kilo", &[], &[theirs]), ["/their/dir/skills"]);

    let config = dir.join("claude");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(
        config.join("settings.json"),
        r#"{"enabledPlugins":{"anyrouter@somewhere":true}}"#,
    )
    .unwrap();
    let env = [("CLAUDE_CONFIG_DIR", config.to_str().unwrap())];
    assert!(found(&dir, "claude", &[], &env).is_empty());
}
