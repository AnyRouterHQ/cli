//! The model team: one model per role beside the main one. A launch resolves
//! it once into a [`Team`], and each agent that can run a team renders that
//! value its own way (`claude`, `codex`, `grok`, `opencode`; Crush in `spawn`).
//! A role nobody set stays None and follows the main model, so a launch with no
//! team is unchanged.

pub(crate) mod claude;
pub(crate) mod codex;
pub(crate) mod grok;
pub(crate) mod opencode;
pub(crate) mod skills;

use std::collections::HashMap;

use crate::config::{Config, YamlValue};
use crate::parse::{get_string_flag, FlagValue};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Planning, review and hard bugs.
    Think,
    /// Implementation.
    Code,
    /// Search, summaries and background work.
    Fast,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Think, Role::Code, Role::Fast];

    /// The flag, the config key and the row label.
    pub fn name(self) -> &'static str {
        match self {
            Role::Think => "think",
            Role::Code => "code",
            Role::Fast => "fast",
        }
    }

    pub fn named(name: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.name() == name)
    }

    /// What the role is for, as the agent and the user read it.
    pub fn job(self) -> &'static str {
        match self {
            Role::Think => "planning, code review and hard bugs",
            Role::Code => "implementation",
            Role::Fast => "search, summaries and background work",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Team {
    think: Option<String>,
    code: Option<String>,
    fast: Option<String>,
}

impl Team {
    pub fn get(&self, role: Role) -> Option<&str> {
        match role {
            Role::Think => &self.think,
            Role::Code => &self.code,
            Role::Fast => &self.fast,
        }
        .as_deref()
    }

    pub fn set(&mut self, role: Role, id: Option<String>) {
        *match role {
            Role::Think => &mut self.think,
            Role::Code => &mut self.code,
            Role::Fast => &mut self.fast,
        } = id;
    }

    /// The roles that have a model of their own.
    pub fn members(&self) -> impl Iterator<Item = (Role, &str)> {
        Role::ALL
            .into_iter()
            .filter_map(|role| self.get(role).map(|id| (role, id)))
    }

    pub fn is_empty(&self) -> bool {
        self.members().next().is_none()
    }

    /// Take a config entry when its key is a role.
    pub(crate) fn read(&mut self, key: &str, value: &YamlValue) -> bool {
        let Some(role) = Role::named(key) else {
            return false;
        };
        let id = value.as_string_lossy();
        self.set(role, Some(id).filter(|s| !s.trim().is_empty()));
        true
    }

    pub(crate) fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "think": self.think, "code": self.code, "fast": self.fast })
    }
}

/// The roles `agent` has a place for. Crush has a small model and no way to
/// give a subagent one of its own.
pub fn roles(agent: &str) -> &'static [Role] {
    match agent {
        "claude" | "codex" | "grok" | "opencode" | "kilo" => &Role::ALL,
        "crush" => &[Role::Fast],
        _ => &[],
    }
}

/// The agents anyr can hand a team to.
pub fn supports(agent: &str) -> bool {
    !roles(agent).is_empty()
}

/// The saved team of `agent`: its own roles, then the shared ones.
pub(crate) fn saved(cfg: &Config, agent: &str) -> Team {
    let own = cfg.agent_binding(agent).map(|b| &b.team);
    let mut team = Team::default();
    for &role in roles(agent) {
        let id = own
            .and_then(|t| t.get(role))
            .or_else(|| cfg.team.get(role))
            .map(str::to_string);
        team.set(role, id);
    }
    team
}

/// The team of one launch, as the ids the agent sends: `--think`, `--code` and
/// `--fast`, then what is saved. A `/model` slot flag (`--opus`) replaces a
/// saved role for this launch, but alone it sets no role. Only Claude Code has
/// slots.
pub(crate) fn resolve(
    flags: &HashMap<String, FlagValue>,
    cfg: Option<&Config>,
    agent: &str,
) -> Team {
    let mut team = Team::default();
    let saved = cfg.map(|c| saved(c, agent)).unwrap_or_default();
    for &role in roles(agent) {
        let slot = || {
            let flag = (agent == "claude").then(|| claude::slot(role));
            flag.and_then(|flag| get_string_flag(flags, flag))
        };
        let id = get_string_flag(flags, role.name())
            .or_else(|| saved.get(role).map(|id| slot().unwrap_or(id.to_string())));
        team.set(
            role,
            id.map(|id| crate::spawn::model_id_for_tool(agent, &id, None)),
        );
    }
    team
}

/// The command that switches the main model to another AnyRouter model.
fn switch_command(agent: &str) -> Option<&'static str> {
    match agent {
        "claude" | "pi" => Some("/model"),
        "opencode" | "kilo" => Some("/models"),
        _ => None,
    }
}

/// The launch lines: who does what, and what the session has.
pub(crate) fn banner(
    agent: &str,
    team: &Team,
    main: &str,
    mcp: bool,
    skills: usize,
) -> Vec<String> {
    let mut who = format!("anyr: main {main}");
    for (role, id) in team.members() {
        who.push_str(&format!(" · {} {id}", role.name()));
    }
    let mut has = Vec::new();
    has.extend(switch_command(agent).map(|command| format!("{command} switches")));
    has.extend(mcp.then(|| "MCP on".to_string()));
    if skills > 0 {
        let s = if skills == 1 { "" } else { "s" };
        has.push(format!("{skills} skill{s}"));
    }
    let mut lines = vec![who];
    if !has.is_empty() {
        lines.push(format!("anyr: {}", has.join(" · ")));
    }
    lines
}

/// A team for `agent` from the gateway's model recommendations, for the user to
/// review. Err when it recommends nothing for any role.
pub(crate) fn suggest(agent: &str, base: &str, key: Option<&str>) -> Result<Team, String> {
    let ask = |role: Role| match roles(agent).contains(&role) {
        true => recommend(base, key, role),
        false => Ok(None),
    };
    let (think, (code, fast)) = crate::cmd::launch::both(
        || ask(Role::Think),
        || crate::cmd::launch::both(|| ask(Role::Code), || ask(Role::Fast)),
    );
    let team = Team {
        think: think?,
        code: code?,
        fast: fast?,
    };
    if team.is_empty() {
        return Err("The gateway has no model recommendations for this account.".into());
    }
    Ok(team)
}

fn recommend(base: &str, key: Option<&str>, role: Role) -> Result<Option<String>, String> {
    let task = match role {
        Role::Think => "reasoning",
        Role::Code => "coding",
        Role::Fast => "cheap",
    };
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "models_list",
            "arguments": { "task": task, "rank": true, "limit": 1 },
        },
    });
    let accept = (
        "Accept".to_string(),
        "application/json, text/event-stream".to_string(),
    );
    let (status, text) = crate::http::http_send(
        "POST",
        &crate::cmd::mcp::mcp_url(base),
        key,
        &[accept],
        Some(&body.to_string()),
    )?;
    if !(200..300).contains(&status) {
        return Err(crate::http::status_error(status, &text));
    }
    first_recommended(&text)
        .ok_or_else(|| "Could not read the gateway's model recommendations.".to_string())
}

/// The best id in a `models_list` reply with `rank` set; `Some(None)` when it lists none.
/// The tool's own JSON is a string inside the JSON-RPC result.
fn first_recommended(reply: &str) -> Option<Option<String>> {
    let reply: serde_json::Value = serde_json::from_str(reply).ok()?;
    let text = reply.pointer("/result/content/0/text")?.as_str()?;
    let rows: serde_json::Value = serde_json::from_str(text).ok()?;
    let first = rows.get("data")?.as_array()?.first();
    Some(
        first
            .and_then(|r| r.get("id")?.as_str())
            .map(str::to_string),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(args: &[&str]) -> HashMap<String, FlagValue> {
        let argv = std::iter::once("claude").chain(args.iter().copied());
        crate::parse::parse_cli_args(argv).unwrap().flags
    }

    fn config(yaml: &str) -> Config {
        crate::config::parse_config(yaml)
    }

    #[test]
    fn a_role_comes_from_its_flag_then_the_agent_then_the_shared_team() {
        let cfg = config(
            "team:\n  think: t/shared\n  code: c/shared\n  fast: f/shared\nagents:\n  claude:\n    think: t/own\n    code: c/own\n",
        );
        let team = resolve(&flags(&["--think", "t/flag"]), Some(&cfg), "claude");
        let ids: Vec<&str> = team.members().map(|(_, id)| id).collect();
        assert_eq!(ids, ["t/flag", "c/own", "f/shared"]);
    }

    #[test]
    fn a_slot_flag_or_saved_tier_alone_is_no_team() {
        // WHY: people who already use the tier keys must get the same launch.
        let cfg = config("profiles:\n  default:\n    claude_opus: o/saved\n");
        assert!(resolve(&flags(&["--opus", "o/flag"]), Some(&cfg), "claude").is_empty());
        // Beside a saved role, the slot flag is this launch's word on it.
        let cfg = config("team:\n  think: t/shared\n");
        let team = resolve(&flags(&["--opus", "o/flag"]), Some(&cfg), "claude");
        assert_eq!(team.get(Role::Think), Some("o/flag"));
        let team = resolve(
            &flags(&["--opus", "o/flag", "--think", "t/flag"]),
            Some(&cfg),
            "claude",
        );
        assert_eq!(team.get(Role::Think), Some("t/flag"));
    }

    #[test]
    fn an_agent_that_cannot_run_a_team_gets_none() {
        let cfg = config("team:\n  think: t/shared\n");
        assert!(resolve(&HashMap::new(), Some(&cfg), "aider").is_empty());
        // Crush has one place for a second model, its small one.
        assert!(resolve(&flags(&["--think", "t/flag"]), Some(&cfg), "crush").is_empty());
    }

    #[test]
    fn a_recommendation_is_read_out_of_the_tool_reply() {
        let reply = |rows: &str| {
            let text = format!(r#"{{"task":"coding","total":1,"data":{rows}}}"#);
            serde_json::json!({ "result": { "content": [{ "type": "text", "text": text }] } })
                .to_string()
        };
        assert_eq!(
            first_recommended(&reply(r#"[{"id":"a/b"},{"id":"c/d"}]"#)),
            Some(Some("a/b".into()))
        );
        assert_eq!(first_recommended(&reply("[]")), Some(None));
        assert_eq!(first_recommended("<html>"), None);
    }
}
