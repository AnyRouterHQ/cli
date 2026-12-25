//! The team in Claude Code: one session-only subagent per role, a short note
//! in the system prompt, and the `/model` rows. All of it travels as flags, so
//! nothing of the user's is edited, and a flag the user passes too is merged:
//! Claude Code reads only the last `--agents`, `--settings` and
//! `--append-system-prompt`.
//!
//! Checked against Claude Code 2.1.358 and code.claude.com/docs/en
//! (cli-reference, sub-agents, settings-reference#modelpicker).

use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use super::{Role, Team};
use crate::config::Profile;

/// The Claude Code model slot, and `anyr claude` flag, a role fills.
pub(crate) fn slot(role: Role) -> &'static str {
    match role {
        Role::Think => "opus",
        Role::Code => "sonnet",
        Role::Fast => "haiku",
    }
}

/// Put each role in its slot, over the saved tier models.
pub(crate) fn fill_slots(profile: &mut Profile, team: &Team) {
    for (role, id) in team.members() {
        let slot = match role {
            Role::Think => &mut profile.claude_opus,
            Role::Code => &mut profile.claude_sonnet,
            Role::Fast => &mut profile.claude_haiku,
        };
        *slot = Some(id.to_string());
    }
}

/// What a launch passes: the whole argv, the files it names, and what the
/// user should know.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Rendered {
    pub(crate) args: Vec<String>,
    /// Private files to write before the launch and remove after it.
    pub(crate) files: Vec<(PathBuf, String)>,
    pub(crate) notices: Vec<String>,
}

pub(crate) struct Input<'a> {
    pub(crate) team: &'a Team,
    pub(crate) main: &'a str,
    /// Everything the agent would get without a team.
    pub(crate) args: Vec<String>,
    /// The `modelPicker` in the user's own settings file. Claude Code takes
    /// the whole key from one source, so its rows are carried over.
    pub(crate) own_picker: Option<Value>,
    pub(crate) run_dir: &'a Path,
}

pub(crate) fn render(input: Input<'_>) -> Rendered {
    let Input { team, main, .. } = input;
    let mut out = Rendered {
        args: input.args,
        ..Rendered::default()
    };
    if team.is_empty() {
        return out;
    }
    let dir = input.run_dir;
    let agents = merge_json(&mut out, "--agents", dir, |user| {
        for (role, id) in team.members() {
            user.entry(agent_name(role))
                .or_insert_with(|| subagent(role, id));
        }
    });
    let note = merge_note(&mut out, dir, &note(team, main));
    let settings = merge_json(&mut out, "--settings", dir, |user| {
        let base = user.remove("modelPicker").or(input.own_picker);
        user.insert("modelPicker".into(), picker(team, main, base));
    });
    // In front: a flag after a `claude` subcommand would be the subcommand's.
    out.args
        .splice(0..0, [agents, note, settings].into_iter().flatten());
    out
}

pub(super) fn agent_name(role: Role) -> String {
    format!("anyr-{}", role.name())
}

pub(super) fn subagent(role: Role, id: &str) -> Value {
    json!({
        "description": format!("Use for {}. Runs on {id} through AnyRouter.", role.job()),
        "prompt": format!(
            "You are the {} member of a team of models. Your work is {}. Do the task you were given and report the result briefly, with the file paths that matter.",
            role.name(),
            role.job()
        ),
        // The full id: an alias can resolve to the main model instead.
        "model": id,
    })
}

/// One line: Windows refuses a line break in an argument to a `.cmd` file,
/// which is what npm installs Claude Code as there.
fn note(team: &Team, main: &str) -> String {
    let mut note = format!(
        "AnyRouter runs this session with a team of models. You are the main model ({main}). Subagents you can start: "
    );
    for (role, id) in team.members() {
        note.push_str(&format!("{} ({id}) for {}. ", agent_name(role), role.job()));
    }
    note.push_str(
        "Delegate a task that fits a role and stands on its own; do small steps yourself. Do not pass a model when you start one of these. Paid models spend the user's AnyRouter credits, so start only what the task needs.",
    );
    note
}

/// Main, then each role, then the rows the user already had. What the user
/// wrote about a model of the team stays: their fields go over ours.
fn picker(team: &Team, main: &str, base: Option<Value>) -> Value {
    let mut base = match base {
        Some(Value::Object(map)) => map,
        _ => Map::new(),
    };
    let theirs = match base.remove("options") {
        Some(Value::Array(rows)) => rows,
        _ => Vec::new(),
    };
    let row = |name: &str, id: &str, job: &str| json!({ "model": id, "label": format!("{name} · {id}"), "description": job });
    let mut rows = vec![row("main", main, "the conversation")];
    rows.extend(
        team.members()
            .map(|(role, id)| row(role.name(), id, role.job())),
    );
    rows.extend(theirs);
    let mut options: Vec<Value> = Vec::new();
    for row in rows {
        let same = options.iter_mut().find(|o| o["model"] == row["model"]);
        match (same.and_then(Value::as_object_mut), row) {
            (Some(ours), Value::Object(theirs)) => ours.extend(theirs),
            (_, row) => options.push(row),
        }
    }
    base.insert("options".into(), options.into());
    // WHY: next to the built-in rows Claude Code drops a row whose model a
    // slot already has, which is every role, and shows it as "Custom Opus
    // model" instead.
    base.entry("replaceBuiltInOptions").or_insert(json!(true));
    base.into()
}

/// The flag for a JSON-object option, with `add` applied over the user's own
/// value. A value the user gave as a file goes back out as a private file: its
/// content (a settings file can hold keys) must not show in the process list.
/// None, and a notice, when the user's value cannot be read; theirs then stays.
fn merge_json(
    out: &mut Rendered,
    flag: &str,
    dir: &Path,
    add: impl FnOnce(&mut Map<String, Value>),
) -> Option<String> {
    let user = last_value(&out.args, flag);
    let is_file = user
        .as_ref()
        .is_some_and(|v| !v.trim_start().starts_with('{'));
    let text = match &user {
        None => Ok("{}".to_string()),
        Some(path) if is_file => std::fs::read_to_string(path).map_err(|e| e.to_string()),
        Some(inline) => Ok(inline.clone()),
    };
    let parsed = text.and_then(|t| {
        serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
    });
    let mut merged = match parsed {
        Ok(Value::Object(map)) => map,
        Ok(_) => {
            out.notices.push(format!(
                "your {flag} is not a JSON object, so the team is not added to it."
            ));
            return None;
        }
        Err(e) => {
            out.notices.push(format!(
                "could not read your {flag} ({e}), so the team is not added to it."
            ));
            return None;
        }
    };
    add(&mut merged);
    remove(&mut out.args, flag);
    let merged = Value::Object(merged).to_string();
    Some(if is_file {
        file_flag(out, flag, dir, merged)
    } else {
        format!("{flag}={merged}")
    })
}

const APPEND: &str = "--append-system-prompt";
const APPEND_FILE: &str = "--append-system-prompt-file";

/// The system prompt note, before the user's own text so theirs has the last
/// word. Claude Code before 2.1.283 refuses the flag beside its file form, so
/// the note goes into whichever one the user passed.
fn merge_note(out: &mut Rendered, dir: &Path, note: &str) -> Option<String> {
    if let Some(own) = last_value(&out.args, APPEND) {
        remove(&mut out.args, APPEND);
        return Some(format!("{APPEND}={note} {own}"));
    }
    let Some(path) = last_value(&out.args, APPEND_FILE) else {
        return Some(format!("{APPEND}={note}"));
    };
    match std::fs::read_to_string(path) {
        Ok(own) => {
            remove(&mut out.args, APPEND_FILE);
            Some(file_flag(out, APPEND_FILE, dir, format!("{note}\n\n{own}")))
        }
        Err(e) => {
            out.notices.push(format!(
                "could not read your {APPEND_FILE} ({e}), so the team is not added to it."
            ));
            None
        }
    }
}

fn file_flag(out: &mut Rendered, flag: &str, dir: &Path, body: String) -> String {
    let path = dir.join(flag.trim_start_matches('-'));
    let arg = format!("{flag}={}", path.display());
    out.files.push((path, body));
    arg
}

/// Where `flag` is in `args`, as (index, tokens it takes, value).
fn uses<'a>(args: &'a [String], flag: &str) -> Vec<(usize, usize, &'a str)> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < args.len() && args[i] != "--" {
        let rest = args[i].strip_prefix(flag);
        let hit = match (rest, args.get(i + 1)) {
            (Some(""), Some(value)) => Some((i, 2, value.as_str())),
            (Some(rest), _) => rest.strip_prefix('=').map(|value| (i, 1, value)),
            _ => None,
        };
        i += hit.map_or(1, |(_, tokens, _)| tokens);
        found.extend(hit);
    }
    found
}

/// The value Claude Code would use: the last one.
fn last_value(args: &[String], flag: &str) -> Option<String> {
    uses(args, flag).last().map(|(_, _, v)| v.to_string())
}

fn remove(args: &mut Vec<String>, flag: &str) {
    let spans: Vec<(usize, usize)> = uses(args, flag).iter().map(|u| (u.0, u.1)).collect();
    for (at, tokens) in spans.into_iter().rev() {
        args.drain(at..at + tokens);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn team() -> Team {
        let mut team = Team::default();
        team.set(Role::Think, Some("t/think".into()));
        team.set(Role::Fast, Some("anyrouter/free".into()));
        team
    }

    fn run(team: &Team, args: &[&str], own_picker: Option<Value>) -> Rendered {
        render(Input {
            team,
            main: "m/main",
            args: args.iter().map(|s| s.to_string()).collect(),
            own_picker,
            run_dir: Path::new("/run-dir"),
        })
    }

    fn flag(out: &Rendered, name: &str) -> Value {
        let text = last_value(&out.args, name).unwrap();
        serde_json::from_str(&text).unwrap()
    }

    fn models(picker: &Value) -> Vec<&str> {
        let rows = picker["options"].as_array().unwrap();
        rows.iter().map(|r| r["model"].as_str().unwrap()).collect()
    }

    #[test]
    fn no_team_leaves_the_argv_alone() {
        let args = ["--settings", "x.json", "-p", "hi"];
        let out = run(&Team::default(), &args, Some(json!({ "options": [] })));
        assert_eq!(out.args, args);
        assert!(out.files.is_empty() && out.notices.is_empty());
    }

    #[test]
    fn only_the_set_roles_become_subagents_and_rows() {
        let out = run(&team(), &["-p", "hi"], None);
        let agents = flag(&out, "--agents");
        let names: Vec<&String> = agents.as_object().unwrap().keys().collect();
        assert_eq!(names, ["anyr-fast", "anyr-think"]);
        // WHY: the alias `opus` can resolve to the main model.
        assert_eq!(agents["anyr-think"]["model"], "t/think");
        let settings = flag(&out, "--settings");
        assert_eq!(
            models(&settings["modelPicker"]),
            ["m/main", "t/think", "anyrouter/free"]
        );
        let note = last_value(&out.args, APPEND).unwrap();
        assert!(note.contains("anyr-think (t/think)") && !note.contains("anyr-code"));
        assert_eq!(&out.args[3..], ["-p", "hi"]);
    }

    #[test]
    fn the_users_own_flags_are_merged_and_theirs_win() {
        let out = run(
            &team(),
            &[
                "--agents",
                r#"{"mine":{"description":"d"},"anyr-think":{"description":"my own"}}"#,
                "--append-system-prompt=Reply in French",
                "--settings",
                r#"{"theme":"dark","modelPicker":{"replaceBuiltInOptions":false,"options":[{"model":"u/own"}]}}"#,
                "--resume",
            ],
            Some(json!({ "options": [{ "model": "u/file" }] })),
        );
        let agents = flag(&out, "--agents");
        assert_eq!(agents["mine"]["description"], "d");
        assert_eq!(agents["anyr-think"]["description"], "my own");
        assert_eq!(agents["anyr-fast"]["model"], "anyrouter/free");
        assert!(last_value(&out.args, APPEND)
            .unwrap()
            .ends_with("Reply in French"));
        let settings = flag(&out, "--settings");
        assert_eq!(settings["theme"], "dark");
        let picker = &settings["modelPicker"];
        assert_eq!(picker["replaceBuiltInOptions"], false);
        // `--settings` outranks the settings file, in Claude Code too.
        assert_eq!(
            models(picker),
            ["m/main", "t/think", "anyrouter/free", "u/own"]
        );
        for name in ["--agents", APPEND, "--settings"] {
            assert_eq!(uses(&out.args, name).len(), 1, "{name}: {:?}", out.args);
        }
        assert_eq!(out.args.last().unwrap(), "--resume");
    }

    #[test]
    fn rows_from_the_users_settings_file_are_kept() {
        let own = json!({ "options": [{ "model": "u/file" }, { "model": "t/think", "behavesAs": "opus" }] });
        let settings = flag(&run(&team(), &[], Some(own)), "--settings");
        assert_eq!(
            models(&settings["modelPicker"]),
            ["m/main", "t/think", "anyrouter/free", "u/file"]
        );
        assert_eq!(settings["modelPicker"]["options"][1]["behavesAs"], "opus");
    }

    #[test]
    fn a_settings_file_is_merged_without_showing_its_content() {
        let dir = crate::test_dir::TestDir::new("team-settings");
        let file = dir.join("s.json");
        std::fs::write(&file, r#"{"env":{"SECRET":"hunter2"}}"#).unwrap();
        let out = run(&team(), &["--settings", file.to_str().unwrap()], None);
        // WHY: argv is visible to every user of the machine.
        assert!(!out.args.iter().any(|a| a.contains("hunter2")));
        assert_eq!(
            last_value(&out.args, "--settings").unwrap(),
            Path::new("/run-dir").join("settings").to_str().unwrap()
        );
        let written: Value = serde_json::from_str(&out.files[0].1).unwrap();
        assert_eq!(written["env"]["SECRET"], "hunter2");
        assert_eq!(models(&written["modelPicker"])[0], "m/main");
    }

    #[test]
    fn a_value_that_cannot_be_read_stays_as_the_user_wrote_it() {
        let out = run(&team(), &["--settings", "/no/such.json"], None);
        assert_eq!(
            last_value(&out.args, "--settings").as_deref(),
            Some("/no/such.json")
        );
        assert_eq!(out.notices.len(), 1);
        assert!(last_value(&out.args, "--agents").is_some());
    }

    #[test]
    fn a_prompt_file_carries_the_note_and_text_after_the_separator_is_no_flag() {
        let dir = crate::test_dir::TestDir::new("team-prompt");
        let file = dir.join("p.md");
        std::fs::write(&file, "Reply in French").unwrap();
        let out = run(
            &team(),
            &[
                APPEND_FILE,
                file.to_str().unwrap(),
                "--",
                "--agents",
                "is a flag",
            ],
            None,
        );
        assert!(last_value(&out.args, APPEND).is_none());
        assert!(out.files[0].1.contains("anyr-think") && out.files[0].1.ends_with("French"));
        assert!(out
            .args
            .ends_with(&["--".into(), "--agents".into(), "is a flag".into()]));
    }
}
