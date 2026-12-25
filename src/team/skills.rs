//! Load a local plugin's skills into a Claude Code session with
//! `--plugin-dir`. Only a directory the user names is read; nothing ships
//! with anyr. The plugin's MCP servers are left out, because the launch
//! already connects the gateway and a second copy would list every tool twice.

use std::path::{Path, PathBuf};

const MANIFEST: &str = ".claude-plugin/plugin.json";

/// A plugin directory that exists, and how many skills it holds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plugin {
    dir: PathBuf,
    pub(crate) skills: usize,
}

/// `launcher.skills` as it is saved: a directory that exists, spelled in full
/// so a launch from another folder finds it.
pub(crate) fn absolute_dir(dir: &str) -> Result<String, String> {
    let full = std::fs::canonicalize(dir)
        .map_err(|e| format!("launcher.skills is off or a plugin directory; {dir}: {e}"))?;
    if find(Some(&full.to_string_lossy())).is_none() {
        return Err(format!(
            "{dir} is not a plugin directory: it has no skills/<name>/SKILL.md."
        ));
    }
    Ok(full.to_string_lossy().into_owned())
}

/// The plugin `setting` names. None when it is unset, `off`, gone or empty.
pub(crate) fn find(setting: Option<&str>) -> Option<Plugin> {
    let dir = PathBuf::from(setting.filter(|s| *s != "off")?);
    let skills = std::fs::read_dir(dir.join("skills"))
        .ok()?
        .flatten()
        .filter(|e| e.path().join("SKILL.md").is_file())
        .count();
    (skills > 0).then_some(Plugin { dir, skills })
}

impl Plugin {
    /// Where the copy for a launch goes. It keeps the directory's name, which
    /// is the plugin's name when it has no manifest.
    pub(crate) fn copy_path(&self, run_dir: &Path) -> PathBuf {
        run_dir
            .join("plugin")
            .join(self.dir.file_name().unwrap_or("skills".as_ref()))
    }

    /// Copy the plugin without its MCP servers. A copy, not links: Claude Code
    /// does not load a path that leads out of the plugin.
    pub(crate) fn copy_to(&self, run_dir: &Path) -> std::io::Result<()> {
        let to = self.copy_path(run_dir);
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
