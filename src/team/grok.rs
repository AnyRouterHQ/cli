//! The team in Grok: one agent file per role and a table for its model, both in
//! the private `GROK_HOME` a launch uses. That directory outlives the launch, so
//! a role that is no longer set loses its file. `agents` there is never a link
//! into the user's `~/.grok`.
//!
//! Checked against Grok 2.0.21 and its user guide (subagents, configuration).

use std::path::Path;

use super::claude::{agent_name, subagent};
use super::{Role, Team};
use crate::spawn::{grok_config_with_model_table, grok_config_with_session_summary};

/// `home` already holds the config of a launch without a team.
pub(crate) fn configure(home: &Path, team: &Team, base_url: &str) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        let agents = home.join("agents");
        let config = home.join("config.toml");
        for role in Role::ALL {
            let name = agent_name(role);
            let file = agents.join(format!("{name}.md"));
            let Some(id) = team.get(role) else {
                match std::fs::remove_file(&file) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => continue,
                }
            };
            let agent = subagent(role, id);
            let field = |key: &str| agent[key].as_str().unwrap_or_default().to_string();
            std::fs::create_dir_all(&agents)?;
            // No quotes: Grok would take them as part of the model id.
            std::fs::write(
                &file,
                format!(
                    "---\nname: {name}\ndescription: {}\nmodel: {id}\n---\n{}\n",
                    field("description"),
                    field("prompt")
                ),
            )?;
            let mut text = std::fs::read_to_string(&config)?;
            if role == Role::Fast {
                text = grok_config_with_session_summary(&text, id);
            }
            std::fs::write(&config, grok_config_with_model_table(&text, id, base_url))?;
        }
        Ok(())
    };
    write().map_err(|e| format!("Could not write the team in {}: {e}", home.display()))
}
