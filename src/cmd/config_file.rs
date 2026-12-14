//! `config edit` and `config open`: hand the config file to an editor or to
//! the system opener.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::Path;
use std::process::Command;

use crate::cmd::dispatch::{config_path, hint};
use crate::config::{ensure_private_dir, load_config, open_private, split_args};
use crate::parse::ParsedArgs;
use crate::term;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Os {
    Mac,
    Windows,
    Other,
}

impl Os {
    pub(crate) fn current() -> Os {
        if cfg!(target_os = "macos") {
            Os::Mac
        } else if cfg!(target_os = "windows") {
            Os::Windows
        } else {
            Os::Other
        }
    }
}

/// Editors to try, in order: `$VISUAL`, then `$EDITOR` (each split like
/// `launcher.<agent>.args`, so `code -w` works), then the platform default.
/// An editor the user named is the only candidate. The Unix default is the
/// first of three that is installed, so the caller picks.
pub(crate) fn editor_candidates(env: &BTreeMap<String, String>, os: Os) -> Vec<Vec<String>> {
    for name in ["VISUAL", "EDITOR"] {
        let argv = env.get(name).map(|v| split_args(v)).unwrap_or_default();
        if !argv.is_empty() {
            return vec![argv];
        }
    }
    let argv = |words: &[&str]| words.iter().map(|w| w.to_string()).collect();
    match os {
        // `-W` waits for the app to quit, so "Saved" is never printed early.
        Os::Mac => vec![argv(&["open", "-W", "-t"])],
        Os::Windows => vec![argv(&["notepad"])],
        Os::Other => vec![argv(&["sensible-editor"]), argv(&["nano"]), argv(&["vi"])],
    }
}

fn launch_editor(candidates: &[Vec<String>], path: &Path) -> Result<(), String> {
    for argv in candidates {
        match Command::new(&argv[0]).args(&argv[1..]).arg(path).status() {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => {
                return Err(format!("editor `{}` exited with {status}", argv[0]));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(format!("could not start editor `{}`: {e}", argv[0])),
        }
    }
    let tried: Vec<&str> = candidates.iter().map(|a| a[0].as_str()).collect();
    Err(format!(
        "no editor found (tried {}). Set $VISUAL or $EDITOR, for example `code -w`.",
        tried.join(", ")
    ))
}

fn create_if_missing(path: &Path) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        ensure_private_dir(dir).map_err(|e| format!("could not secure config dir: {e}"))?;
    }
    match open_private(path, true) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(e) => Err(format!("could not create {}: {e}", path.display())),
    }
}

/// Open `path` in the editor, then read it again and say what is active. A
/// file that does not parse afterwards is an error, not "Saved". The flag is
/// whether the editor changed the file: quitting without a change saved
/// nothing, and the text says so.
pub(crate) fn edit_file(
    path: &Path,
    env: &BTreeMap<String, String>,
    os: Os,
) -> Result<(bool, String), String> {
    create_if_missing(path)?;
    let before = std::fs::read(path).ok();
    launch_editor(&editor_candidates(env, os), path)?;
    let changed = before != std::fs::read(path).ok();
    let active = load_config(path)?.unwrap_or_default().active_profile;
    let said = if changed {
        term::ok("Saved")
    } else {
        "No changes to".to_string()
    };
    Ok((
        changed,
        format!("{said} {}\nActive account  {active}", path.display()),
    ))
}

pub(crate) fn run(
    verb: &str,
    parsed: &ParsedArgs,
    env: &BTreeMap<String, String>,
) -> Result<i32, String> {
    let path = config_path(parsed, env);
    if verb == "open" {
        return Ok(open_file(&path, parsed.flag_true("json")));
    }
    if !term::is_interactive() {
        return Err(hint(&format!(
            "`{{bin}} config edit` needs a terminal. The config file is {}",
            path.display()
        )));
    }
    println!("{}", edit_file(&path, env, Os::current())?.1);
    Ok(0)
}

fn open_file(path: &Path, json: bool) -> i32 {
    let shown = path.display().to_string();
    let opened = path.exists() && crate::auth::open_url(&shown);
    if json {
        crate::cmd::view::print_json(&serde_json::json!({ "path": shown, "opened": opened }));
    } else if opened {
        println!("Opened {shown}");
    } else {
        print_unopened(&shown);
    }
    0
}

fn print_unopened(shown: &str) {
    println!("{shown}");
    println!(
        "{}",
        term::dim(&format!(
            "No opener worked here. `{} config edit` edits it in this terminal.",
            crate::help::invoked_bin()
        ))
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn first(env: &BTreeMap<String, String>, os: Os) -> Vec<String> {
        editor_candidates(env, os).remove(0)
    }

    #[test]
    fn visual_beats_editor_beats_the_platform_default() {
        let both = env(&[("VISUAL", "code -w"), ("EDITOR", "nano")]);
        assert_eq!(first(&both, Os::Other), ["code", "-w"]);
        assert_eq!(first(&env(&[("EDITOR", "nano")]), Os::Other), ["nano"]);
        // WHY: an empty VISUAL is how people turn it off, so EDITOR wins.
        let blank = env(&[("VISUAL", "  "), ("EDITOR", "hx")]);
        assert_eq!(first(&blank, Os::Mac), ["hx"]);
    }

    #[test]
    fn a_named_editor_is_never_replaced_by_the_default() {
        let named = env(&[("EDITOR", "no-such-editor")]);
        assert_eq!(editor_candidates(&named, Os::Other).len(), 1);
    }

    #[test]
    fn platform_defaults() {
        let none = env(&[]);
        assert_eq!(first(&none, Os::Mac), ["open", "-W", "-t"]);
        assert_eq!(first(&none, Os::Windows), ["notepad"]);
        let unix: Vec<String> = editor_candidates(&none, Os::Other)
            .into_iter()
            .map(|a| a[0].clone())
            .collect();
        assert_eq!(unix, ["sensible-editor", "nano", "vi"]);
    }

    #[cfg(unix)]
    mod run_editor {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        fn editor(dir: &Path, name: &str, marker: &str) -> String {
            let script = dir.join(name);
            std::fs::write(
                &script,
                format!("#!/bin/sh\nprintf '# {marker}\\n' >> \"$1\"\n"),
            )
            .unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            script.display().to_string()
        }

        fn scratch(name: &str) -> crate::test_dir::TestDir {
            let dir = crate::test_dir::TestDir::new(&format!("anyr-edit-{name}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        #[test]
        fn visual_runs_when_both_are_set() {
            let dir = scratch("both");
            let path = dir.join("config.yaml");
            std::fs::write(&path, "active_profile: work\n").unwrap();
            let e = env(&[
                ("VISUAL", &editor(&dir, "visual.sh", "from-visual")),
                ("EDITOR", &editor(&dir, "editor.sh", "from-editor")),
            ]);
            let (changed, said) = edit_file(&path, &e, Os::Other).unwrap();
            assert!(changed, "the editor appended to the file");
            let body = std::fs::read_to_string(&path).unwrap();
            assert!(
                body.contains("from-visual") && !body.contains("from-editor"),
                "{body}"
            );
            assert!(
                said.contains("Saved") && said.contains(&path.display().to_string()),
                "{said}"
            );
            // WHY: the account line comes from the file as saved, not from before.
            assert!(said.contains("Active account  work"), "{said}");
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn quitting_the_editor_without_a_change_says_no_changes() {
            // WHY: "Saved" over a file nobody touched made the user wonder
            // what had been written.
            let dir = scratch("same");
            let path = dir.join("config.yaml");
            std::fs::write(&path, "active_profile: work\n").unwrap();
            let (changed, said) = edit_file(&path, &env(&[("EDITOR", "true")]), Os::Other).unwrap();
            assert!(!changed);
            assert!(said.starts_with("No changes to"), "{said}");
            assert!(!said.contains("Saved"), "{said}");
            // A file the editor creates and leaves empty is no change either.
            let fresh = dir.join("fresh.yaml");
            let (changed, _) = edit_file(&fresh, &env(&[("EDITOR", "true")]), Os::Other).unwrap();
            assert!(!changed);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn an_edit_that_leaves_the_file_unreadable_is_not_saved() {
            // WHY: "Saved" over a file the next command cannot read sends the
            // user on thinking the keys are safe.
            let dir = scratch("broken");
            let path = dir.join("config.yaml");
            std::fs::write(
                &path,
                "active_profile: work\nprofiles:\n  work:\n    api_key: k\n",
            )
            .unwrap();
            let script = dir.join("break.sh");
            std::fs::write(&script, "#!/bin/sh\nprintf 'profiles: [\\n' >> \"$1\"\n").unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            // Run through `sh`, so a fork in a parallel test cannot hold the
            // script open when it is executed ("text file busy").
            let e = env(&[("EDITOR", &format!("sh {}", script.display()))]);
            let err = edit_file(&path, &e, Os::Other).unwrap_err();
            assert!(err.contains("line 5"), "{err}");
            assert!(!err.contains("Saved"), "{err}");
            assert!(err.contains(&path.display().to_string()), "{err}");
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_missing_file_is_created_empty_and_private() {
            let dir = scratch("missing");
            let path = dir.join("nested").join("config.yaml");
            let e = env(&[("EDITOR", "true")]);
            edit_file(&path, &e, Os::Other).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "");
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
            let _ = std::fs::remove_dir_all(&dir);
        }

        #[test]
        fn a_failing_or_missing_editor_is_an_error_that_names_it() {
            let dir = scratch("fail");
            let path = dir.join("config.yaml");
            let err = edit_file(&path, &env(&[("EDITOR", "false")]), Os::Other).unwrap_err();
            assert!(err.contains("editor `false`"), "{err}");
            let err = edit_file(&path, &env(&[("EDITOR", "no-such-editor-anyr")]), Os::Other)
                .unwrap_err();
            assert!(err.contains("no-such-editor-anyr"), "{err}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
