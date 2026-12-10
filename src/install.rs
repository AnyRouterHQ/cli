//! Resolve a coding-agent binary, and optionally install it (`--install`).

#[cfg(feature = "native")]
use std::process::Command;

use crate::spawn::canonical_tool;
use crate::term;

/// `ANYR_AGENTS` overrides PATH detection (tests / dump). Unset = probe PATH.
/// Empty / `-` / `none` = nothing installed. Comma list = those ids.
pub fn agents_override(env: &std::collections::BTreeMap<String, String>) -> Option<Vec<String>> {
    let raw = env.get("ANYR_AGENTS")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "-" || trimmed.eq_ignore_ascii_case("none") {
        return Some(Vec::new());
    }
    Some(
        trimmed
            .split(',')
            .map(|s| crate::spawn::canonical_tool(s.trim()).to_string())
            .filter(|s| !s.is_empty())
            .collect(),
    )
}

/// Whether this agent can be launched: override list, `ANYROUTER_*_PATH`, or PATH.
pub fn agent_available(
    id: &str,
    command: &str,
    env: &std::collections::BTreeMap<String, String>,
) -> bool {
    if let Some(list) = agents_override(env) {
        let id = crate::spawn::canonical_tool(id);
        return list.iter().any(|s| s == id);
    }
    if let Some(agent) = crate::agents::agent(id) {
        if env
            .get(agent.path_env)
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false)
        {
            return true;
        }
    }
    resolve_executable(command).is_some()
}

pub fn available_agents(
    env: &std::collections::BTreeMap<String, String>,
    command_for: impl Fn(&str) -> String,
) -> Vec<(&'static str, &'static str)> {
    crate::agents::AGENTS
        .iter()
        .filter(|a| agent_available(a.id, &command_for(a.id), env))
        .map(|a| (a.id, a.name))
        .collect()
}

pub fn missing_agents(
    env: &std::collections::BTreeMap<String, String>,
    command_for: impl Fn(&str) -> String,
) -> Vec<(&'static str, &'static str)> {
    crate::agents::AGENTS
        .iter()
        .filter(|a| !agent_available(a.id, &command_for(a.id), env))
        .map(|a| (a.id, a.name))
        .collect()
}

pub fn missing_tool_hint(command: &str, agent: &crate::agents::Agent) -> String {
    format!(
        "Could not find the \"{command}\" binary for {} on your PATH.\n\n\
Install it:\n  {}\n  Docs: {}\n\n\
Already installed somewhere else? Point AnyRouter at it:\n\
  • flag: --command-path /path/to/{command}\n\
  • env:  {}=/path/to/{command}\n",
        agent.name, agent.install, agent.docs, agent.path_env
    )
}

/// Persist `tools[id].command` only for a real path override, not a PATH hit
/// that resolved the builtin name to `/usr/bin/claude`.
pub fn should_persist_command(resolved: &str, builtin: &str) -> bool {
    let trimmed = resolved.trim();
    if trimmed.is_empty() || trimmed == builtin {
        return false;
    }
    trimmed.contains('/') || trimmed.contains('\\') || trimmed.starts_with('.')
}

pub fn resolve_executable(command: &str) -> Option<String> {
    if command.contains('/') || command.contains('\\') || command.starts_with('.') {
        return Some(command.to_string());
    }
    #[cfg(not(feature = "native"))]
    {
        let _ = command;
        return None;
    }
    #[cfg(feature = "native")]
    {
        thread_local! {
            static HITS: std::cell::RefCell<std::collections::HashMap<String, Option<String>>> =
                std::cell::RefCell::new(std::collections::HashMap::new());
        }
        HITS.with(|hits| {
            if let Some(cached) = hits.borrow().get(command) {
                return cached.clone();
            }
            let found = find_on_path(command);
            // Cache hits only. A miss must be retried after `--install`
            // (PATH changes in-process; a cached None would always fail).
            if found.is_some() {
                hits.borrow_mut().insert(command.to_string(), found.clone());
            }
            found
        })
    }
}

/// Walk `PATH` in-process. Spawning `which`/`where` six times delayed the launcher.
#[cfg(feature = "native")]
pub(crate) fn find_on_path(command: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var_os("PATHEXT")
            .map(|v| {
                v.to_string_lossy()
                    .split(';')
                    .map(|s| s.to_string())
                    .collect()
            })
            .unwrap_or_else(|| {
                [".EXE", ".CMD", ".BAT", ".COM"]
                    .into_iter()
                    .map(str::to_string)
                    .collect()
            })
    } else {
        Vec::new()
    };
    for dir in std::env::split_paths(&path) {
        let direct = dir.join(command);
        if is_runnable(&direct) {
            return Some(direct.to_string_lossy().into_owned());
        }
        for ext in &exts {
            if command.rsplit('.').next().is_some_and(|e| {
                !e.is_empty() && e.eq_ignore_ascii_case(ext.trim_start_matches('.'))
            }) {
                continue;
            }
            let candidate = dir.join(format!("{command}{ext}"));
            if is_runnable(&candidate) {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

#[cfg(feature = "native")]
fn is_runnable(path: &std::path::Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(not(feature = "native"))]
pub fn run_installer(_install_command: &str) -> bool {
    false
}

/// Run the installer in a scratch directory. A download script writes its
/// tarballs and logs into its working directory, which must not be the
/// project the user launched anyr from.
#[cfg(feature = "native")]
pub fn run_installer(install_command: &str) -> bool {
    let Some(scratch) = scratch_dir() else {
        return false;
    };
    let ok = Command::new("sh")
        .arg("-c")
        .arg(install_command)
        .current_dir(&scratch)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = std::fs::remove_dir_all(&scratch);
    ok
}

/// A new, empty, private directory under the temp dir. `create_dir` fails on
/// an existing path, so a planted directory or link is never reused.
#[cfg(feature = "native")]
fn scratch_dir() -> Option<std::path::PathBuf> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    for attempt in 0..8 {
        let dir = std::env::temp_dir().join(format!(
            "anyr-install-{}-{stamp}-{attempt}",
            std::process::id()
        ));
        let mut make = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        match make.create(&dir) {
            Ok(()) => return Some(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return None,
        }
    }
    None
}

/// What a launch may do when the agent binary is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    /// `--install`, or an explicit pick in the menu: run the installer.
    Yes,
    /// A person at a TTY: ask y/N first.
    Ask,
    /// A script or agent: never install, fail with the command to run.
    Never,
}

/// Locate `command` on PATH. If missing, `install` decides whether the
/// documented installer runs; it never runs without an explicit yes.
pub fn ensure_tool_installed(
    tool_name: &str,
    command: &str,
    install: Install,
) -> Result<String, String> {
    if let Some(path) = resolve_executable(command) {
        return Ok(path);
    }
    let Some(agent) = crate::agents::agent(tool_name) else {
        return Err(format!(
            "Missing child executable \"{command}\". Install it, or pass --command-path <path>."
        ));
    };
    let want = match install {
        Install::Yes => true,
        Install::Ask => {
            term::is_interactive()
                && term::confirm(&format!(
                    "{} (\"{command}\") isn't on your PATH. Install it now?",
                    agent.name
                ))
        }
        Install::Never => {
            return Err(crate::exit::tag(
                crate::exit::AGENT_NOT_INSTALLED,
                format!(
                    "{} (\"{command}\") is not on PATH; install it with `{}` or pass --install: {bin} {id} --install (or {bin} agents install {id} --yes)",
                    agent.name,
                    agent.install,
                    bin = crate::help::invoked_bin(),
                    id = canonical_tool(tool_name),
                ),
            ))
        }
    };
    if !want {
        return Err(crate::exit::tag(
            crate::exit::AGENT_NOT_INSTALLED,
            missing_tool_hint(command, agent),
        ));
    }
    eprintln!(
        "{}",
        term::dim(&format!("Installing {}…\n  {}", agent.name, agent.install))
    );
    if !run_installer(agent.install) {
        return Err(format!(
            "Installation failed. Try installing it manually:\n  {}",
            agent.install
        ));
    }
    if let Some(path) = resolve_executable(command) {
        return Ok(path);
    }
    Err(format!(
        "{} was installed, but \"{command}\" still isn't on this shell's PATH.\n\n\
Open a new terminal (so PATH reloads), then re-run — or point AnyRouter at it directly:\n\
  • flag: --command-path /path/to/{command}\n\
  • env:  {}=/path/to/{command}\n",
        agent.name, agent.path_env
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_hint_uses_official_npm() {
        let agent = crate::agents::agent("claude").unwrap();
        assert!(agent.install.contains("@anthropic-ai/claude-code"));
        assert!(missing_tool_hint("claude", agent).contains("Claude Code"));
    }

    #[test]
    fn relative_path_is_used_as_is() {
        assert_eq!(
            resolve_executable("./bin/claude").as_deref(),
            Some("./bin/claude")
        );
    }

    #[test]
    fn resolve_executable_finds_a_real_binary() {
        #[cfg(unix)]
        {
            let found = resolve_executable("true");
            assert!(
                found.as_deref().is_some_and(|p| p.ends_with("true")),
                "expected true on PATH, got {found:?}"
            );
        }
    }

    #[test]
    fn agents_override_empty_means_none() {
        let mut env = std::collections::BTreeMap::new();
        assert!(agents_override(&env).is_none());
        env.insert("ANYR_AGENTS".into(), "".into());
        assert_eq!(agents_override(&env), Some(vec![]));
        env.insert("ANYR_AGENTS".into(), "none".into());
        assert_eq!(agents_override(&env), Some(vec![]));
        env.insert("ANYR_AGENTS".into(), "claude, grok".into());
        assert_eq!(
            agents_override(&env),
            Some(vec!["claude".into(), "grok".into()])
        );
    }

    #[test]
    fn agent_available_honors_override() {
        let mut env = std::collections::BTreeMap::new();
        env.insert("ANYR_AGENTS".into(), "codex".into());
        assert!(!agent_available("claude", "claude", &env));
        assert!(agent_available("codex", "codex", &env));
    }

    #[test]
    fn should_persist_only_path_overrides() {
        assert!(!should_persist_command("claude", "claude"));
        assert!(!should_persist_command("", "claude"));
        assert!(should_persist_command("/usr/bin/claude", "claude"));
        assert!(should_persist_command("./bin/claude", "claude"));
    }

    #[test]
    fn misses_are_not_cached_so_install_can_retry() {
        assert!(resolve_executable("anyr-definitely-not-on-path-xyz").is_none());
        #[cfg(unix)]
        {
            assert!(
                resolve_executable("true").is_some(),
                "a miss must not poison later lookups"
            );
        }
    }
}
