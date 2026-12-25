//! The skills a launch hands to the agent, for that launch only: AnyRouter's
//! own, which ship inside anyr, or the ones in a plugin directory the user
//! names (`launcher.skills`). Nothing is written to a folder of the agent's.
//!
//! The directory reaches each agent the way that adds to the user's skills.
//! Checked against Claude Code 2.1.358, OpenCode 1.19.6 and 2.6.7, Kilo
//! 7.11.3, Pi 1.11.0, Grok 2.0.21 and Crush 1.2.1. Codex takes skills only
//! from its own folders, and Qwen Code only from a settings file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const MANIFEST: &str = ".claude-plugin/plugin.json";

/// `assets/skills/<name>/SKILL.md`. The names say AnyRouter because most
/// agents keep one skill per name, and a user can have a `migrate` already.
const BUNDLED: [&str; 6] = [
    "anyr-cli",
    "anyrouter",
    "anyrouter-artifacts",
    "anyrouter-byok",
    "anyrouter-decisions",
    "anyrouter-migrate",
];

/// A plugin directory, and how many skills it holds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plugin {
    dir: PathBuf,
    pub(crate) skills: usize,
    bundled: bool,
}

/// Whether anyr can hand skills to `agent`.
pub(crate) fn supports(agent: &str) -> bool {
    matches!(
        agent,
        "claude" | "opencode" | "kilo" | "pi" | "grok" | "crush"
    )
}

/// `launcher.skills` as it is saved: a directory that exists, spelled in full
/// so a launch from another folder finds it.
pub(crate) fn absolute_dir(dir: &str) -> Result<String, String> {
    let full = std::fs::canonicalize(dir)
        .map_err(|e| format!("launcher.skills is off or a plugin directory; {dir}: {e}"))?;
    if named(&full).is_none() {
        return Err(format!(
            "{dir} is not a plugin directory: it has no skills/<name>/SKILL.md."
        ));
    }
    Ok(full.to_string_lossy().into_owned())
}

/// The plugin `setting` names, or AnyRouter's own, kept in anyr's `home`, when
/// it is unset. None when it is `off`, gone or empty.
pub(crate) fn find(setting: Option<&str>, home: &Path) -> Option<Plugin> {
    match setting {
        Some("off") => None,
        Some(dir) => named(Path::new(dir)),
        None => Some(Plugin {
            dir: home.join("bundled").join("anyr"),
            skills: BUNDLED.len(),
            bundled: true,
        }),
    }
}

fn named(dir: &Path) -> Option<Plugin> {
    let skills = std::fs::read_dir(dir.join("skills"))
        .ok()?
        .flatten()
        .filter(|e| e.path().join("SKILL.md").is_file())
        .count();
    (skills > 0).then_some(Plugin {
        dir: dir.to_path_buf(),
        skills,
        bundled: false,
    })
}

impl Plugin {
    /// AnyRouter's own skills, not a directory of the user's.
    pub(crate) fn is_bundled(&self) -> bool {
        self.bundled
    }

    /// Unpack the bundled skills, unless this version already did.
    pub(crate) fn unpack(&self) -> std::io::Result<()> {
        if !self.bundled {
            return Ok(());
        }
        let root = self.skills_dir();
        let files = BUNDLED.map(|name| {
            let text = crate::help::doc(&format!("skill/{name}"));
            (root.join(name).join("SKILL.md"), text)
        });
        let current = |(path, text): &(PathBuf, String)| {
            std::fs::read_to_string(path).is_ok_and(|old| old == *text)
        };
        if files.iter().all(current) {
            return Ok(());
        }
        // Another version's: a skill it had and this one dropped must go.
        let _ = std::fs::remove_dir_all(&root);
        for (path, text) in &files {
            std::fs::create_dir_all(path.parent().unwrap_or(&root))?;
            std::fs::write(path, text)?;
        }
        Ok(())
    }

    /// Claude Code and OpenCode read more than skills from the directory, and
    /// OpenCode writes to it, so they get a copy of a directory of the user's.
    fn copied(&self, agent: &str) -> bool {
        !self.bundled && matches!(agent, "claude" | "opencode" | "kilo")
    }

    /// The plugin directory `agent` reads. A copy keeps the directory's name,
    /// which is the plugin's name when it has no manifest.
    fn root(&self, agent: &str, run_dir: &Path) -> PathBuf {
        if !self.copied(agent) {
            return self.dir.clone();
        }
        run_dir
            .join("plugin")
            .join(self.dir.file_name().unwrap_or("skills".as_ref()))
    }

    pub(crate) fn skills_dir(&self) -> PathBuf {
        self.dir.join("skills")
    }

    /// Point `agent` at the skills through its flags or environment. Grok and
    /// Crush read `skills_dir` from the config file anyr writes them. Err says
    /// why this launch goes without.
    pub(crate) fn attach(
        &self,
        agent: &str,
        run_dir: &Path,
        opencode_major: Option<u32>,
        user_env: &BTreeMap<String, String>,
        args: &mut Vec<String>,
        env: &mut BTreeMap<String, String>,
    ) -> Result<(), String> {
        let root = self.root(agent, run_dir);
        let skills = root.join("skills");
        match agent {
            "claude" => args.insert(0, format!("--plugin-dir={}", root.display())),
            "pi" => {
                args.splice(0..0, ["--skill".into(), skills.display().to_string()]);
            }
            // OpenCode 2 adds these paths to the user's and takes a config
            // directory instead of the user's. OpenCode 1 and Kilo are the
            // other way round.
            "opencode" if opencode_major.is_some_and(|m| m >= 2) => {
                if let Some(text) = env.get_mut("OPENCODE_CONFIG_CONTENT") {
                    let mut config: serde_json::Value =
                        serde_json::from_str(text).unwrap_or_default();
                    config["skills"] = serde_json::json!({ "paths": [skills] });
                    *text = config.to_string();
                }
            }
            "opencode" | "kilo" => {
                let var = if agent == "kilo" {
                    "KILO_CONFIG_DIR"
                } else {
                    "OPENCODE_CONFIG_DIR"
                };
                let theirs = |dir: &&String| !dir.is_empty() && Path::new(dir) != root;
                if user_env.get(var).filter(theirs).is_some() {
                    return Err(format!("{var} is yours, so no skills are added."));
                }
                env.insert(var.into(), root.display().to_string());
            }
            _ => {}
        }
        Ok(())
    }

    /// Copy the plugin for an agent that needs it, without its MCP servers:
    /// the launch already connects the gateway, and a second copy would list
    /// every tool twice. A copy, not links: Claude Code does not load a path
    /// that leads out of the plugin.
    pub(crate) fn copy_to(&self, agent: &str, run_dir: &Path) -> std::io::Result<()> {
        let to = self.root(agent, run_dir);
        if agent != "claude" {
            return copy_dir(&self.skills_dir(), &to.join("skills"), run_dir);
        }
        copy_dir(&self.dir, &to, run_dir)?;
        let _ = std::fs::remove_file(to.join(".mcp.json"));
        let manifest = to.join(MANIFEST);
        let parsed = std::fs::read_to_string(&manifest)
            .ok()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
        if let Some(mut plugin) = parsed {
            if let Some(map) = plugin.as_object_mut() {
                map.remove("mcpServers");
            }
            std::fs::write(&manifest, plugin.to_string())?;
        }
        Ok(())
    }

    /// The plugin when `agent` reads a copy of it that a launch must make.
    pub(crate) fn to_copy(&self, agent: &str) -> Option<&Self> {
        self.copied(agent).then_some(self)
    }
}

fn copy_dir(from: &Path, to: &Path, skip: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (path, kind) = (entry.path(), entry.file_type()?);
        if entry.file_name() == ".git" || path == skip {
            continue;
        }
        if kind.is_dir() {
            copy_dir(&path, &to.join(entry.file_name()), skip)?;
        } else if kind.is_file() {
            std::fs::copy(&path, to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// Ends the line anyr adds to Grok's `[skills] paths`, to find it again: with
/// no `~/.grok` to copy, the same `config.toml` serves every launch.
const GROK_MARK: &str = "# added by anyr";

/// `config.toml` text with `dir` ahead of the user's own `[skills] paths`, or
/// without an earlier launch's when there is none. A user who wrote `skills`
/// as one inline table gets no skills: a second definition of it would make
/// the whole file invalid.
pub(crate) fn grok_config(text: &str, dir: Option<&Path>) -> String {
    let mut lines: Vec<String> = text
        .lines()
        .filter(|line| !line.ends_with(GROK_MARK))
        .map(str::to_string)
        .collect();
    let joined = |lines: Vec<String>| lines.join("\n") + "\n";
    let Some(dir) = dir else {
        return joined(lines);
    };
    let entry = format!("  {}, {GROK_MARK}", serde_json::json!(dir));
    let mut table = "";
    let mut header = None;
    for (i, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if line.starts_with('[') {
            table = line.split('#').next().unwrap_or(line).trim();
            if table == "[skills]" {
                header = Some(i);
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.replace(' ', "");
        match table {
            "[skills]" if key == "paths" => {}
            "" if key == "skills.paths" => {}
            "" if key == "skills" || key.starts_with("skills.") => return joined(lines),
            _ => continue,
        }
        if let Some(rest) = value.trim_start().strip_prefix('[') {
            let mut new = vec![format!("{key} = ["), entry];
            new.extend((!rest.is_empty()).then(|| rest.to_string()));
            lines.splice(i..=i, new);
        }
        return joined(lines);
    }
    let paths = ["paths = [".to_string(), entry, "]".to_string()];
    let header = header.unwrap_or_else(|| {
        lines.push("[skills]".into());
        lines.len() - 1
    });
    lines.splice(header + 1..header + 1, paths);
    joined(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_bundled_skill_is_packed_and_names_itself() {
        let mut dirs: Vec<String> = std::fs::read_dir("assets/skills")
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        dirs.sort();
        assert_eq!(dirs, BUNDLED);
        for name in BUNDLED {
            let text = crate::help::doc(&format!("skill/{name}"));
            // WHY: the Agent Skills format wants the folder's name in the file.
            let head = format!("---\nname: {name}\ndescription: ");
            assert!(text.starts_with(&head), "{name}: {text}");
        }
    }

    #[test]
    fn unpacking_replaces_what_another_version_left() {
        let home = crate::test_dir::TestDir::new("skills-unpack");
        let plugin = find(None, &home).unwrap();
        let old = plugin.skills_dir().join("dropped");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("SKILL.md"), "old").unwrap();
        plugin.unpack().unwrap();
        assert!(!old.exists());
        assert_eq!(named(&plugin.dir).unwrap().skills, plugin.skills);
    }

    #[test]
    fn grok_keeps_the_users_skill_paths() {
        let ours = |text: &str| grok_config(text, Some(Path::new("/a/skills")));
        let added = "\n  \"/a/skills\", # added by anyr\n";
        assert_eq!(ours(""), format!("[skills]\npaths = [{added}]\n"));
        assert_eq!(
            ours("[skills] # mine\ndisabled = [\"x\"]\n[ui]\n"),
            format!("[skills] # mine\npaths = [{added}]\ndisabled = [\"x\"]\n[ui]\n")
        );
        assert_eq!(
            ours("[skills]\npaths = [\n  \"~/own\",\n]\n"),
            format!("[skills]\npaths = [{added}  \"~/own\",\n]\n")
        );
        assert_eq!(
            ours("skills.paths = [\"~/own\"]\n[plugins]\npaths = [\"p\"]\n"),
            format!("skills.paths = [{added}\"~/own\"]\n[plugins]\npaths = [\"p\"]\n")
        );
        let inline = "skills = { paths = [\"~/own\"] }\n";
        assert_eq!(ours(inline), inline);
    }

    #[test]
    fn grok_gets_the_skills_once_and_loses_them_when_they_are_off() {
        let on = |text: &str, dir: &str| grok_config(text, Some(Path::new(dir)));
        let once = on("[ui]\n", "/a");
        assert_eq!(on(&on(&once, "/b"), "/a"), once);
        assert!(!grok_config(&once, None).contains("/a"));
    }
}
