//! The team in Codex: one agent role per team role, set with `-c`, so nothing
//! under `~/.codex` changes. Codex takes a role's model only from a file, which
//! lives as long as the launch.
//!
//! Checked against Codex 0.180.0 and its config schema (`agents.<name>`).

use std::path::Path;

use super::claude::{agent_name, subagent, Rendered};
use super::Team;

/// `args` is everything Codex would get without a team.
pub(crate) fn render(team: &Team, run_dir: &Path, args: Vec<String>) -> Rendered {
    let mut out = Rendered::default();
    for (role, id) in team.members() {
        let name = agent_name(role);
        let agent = subagent(role, id);
        let file = run_dir.join(format!("{name}.toml"));
        // A JSON string is a TOML string too.
        let body = format!(
            "model = {}\ndeveloper_instructions = {}\n",
            agent["model"], agent["prompt"]
        );
        let path = serde_json::json!(file.to_string_lossy());
        out.args.extend([
            "-c".to_string(),
            format!("agents.{name}.description={}", agent["description"]),
            "-c".to_string(),
            format!("agents.{name}.config_file={path}"),
        ]);
        out.files.push((file, body));
    }
    out.args.extend(args);
    out
}
