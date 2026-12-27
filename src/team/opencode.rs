//! OpenCode and Kilo: the models the account can use, for `/models`, and one
//! subagent per role. Both go into the JSON config a launch passes in the
//! environment, which the agent merges over the user's files.
//!
//! Checked against OpenCode 1.19.6 and 2.6.7, Kilo 7.11.3 and
//! opencode.ai/docs (config, agents, models).

use serde_json::{json, Map, Value};

use super::{claude, Role, Team};
use crate::http::CatalogModel;
use crate::spawn::catalog_model_id;

/// The longest environment string an agent can be started with: 128 KiB on
/// Linux and 32,767 characters on Windows, less the rest of the config.
const MODELS_LIMIT: usize = if cfg!(windows) { 28_000 } else { 100_000 };

/// `text` is the config of a launch without a team, listing the main model.
/// `catalog` is in the gateway's order, most used first, so a list that has to
/// be cut loses the least used models.
pub(crate) fn configure(text: &str, team: &Team, catalog: &[CatalogModel]) -> String {
    let mut config: Value = serde_json::from_str(text).unwrap_or_default();
    let reference = |id: &str| format!("anyrouter/{id}");
    let row = |id: &str| {
        let known = catalog.iter().find(|m| catalog_model_id(&m.id) == id);
        // 0 is what the agent assumes for a limit it does not know.
        match known.and_then(|m| Some((m.context_length?, m.max_completion_tokens.unwrap_or(0)))) {
            Some((context, output)) => {
                json!({ "name": id, "limit": { "context": context, "output": output } })
            }
            None => json!({ "name": id }),
        }
    };

    if let Some(models) = config["provider"]["anyrouter"]["models"].as_object_mut() {
        let listed: Vec<String> = models.keys().cloned().collect();
        let team = team.members().map(|(_, id)| id.to_string());
        let rest = catalog
            .iter()
            .filter(|m| m.is_routable() && m.kind() == "chat")
            .map(|m| catalog_model_id(&m.id));
        let mut size = 0;
        for id in listed.into_iter().chain(team).chain(rest) {
            let row = row(&id);
            size += id.len() + row.to_string().len() + 4;
            if size > MODELS_LIMIT {
                break;
            }
            models.insert(id, row);
        }
    }

    // Insert instead of `collect`: `Map`'s `FromIterator` compiles its own sort.
    let mut agents = Map::new();
    for (role, id) in team.members() {
        let mut agent = claude::subagent(role, id);
        agent["mode"] = "subagent".into();
        agent["model"] = reference(id).into();
        agents.insert(claude::agent_name(role), agent);
    }
    if !agents.is_empty() {
        config["agent"] = agents.into();
    }
    if let Some(id) = team.get(Role::Fast) {
        config["small_model"] = reference(id).into();
    }
    config.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_too_long_for_the_environment_keeps_the_main_and_the_first_models() {
        let rows: Vec<CatalogModel> = (0..5_000)
            .map(|i| CatalogModel {
                id: format!("owner/model-{i}"),
                capabilities: vec!["chat".into()],
                context_length: Some(1_000_000),
                ..Default::default()
            })
            .collect();
        let base = r#"{"provider":{"anyrouter":{"models":{"z/main":{}}}}}"#;
        let out = configure(base, &Team::default(), &rows);
        assert!(out.len() < 128 * 1024, "{}", out.len());
        assert!(out.contains("\"z/main\"") && out.contains("\"owner/model-0\""));
        assert!(!out.contains("owner/model-4999"));
    }
}
