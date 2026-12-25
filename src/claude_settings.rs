//! Keep a gateway model out of Claude Code's own default.
//!
//! `/model` inside Claude Code saves its pick to the user `settings.json`, and
//! no flag or variable turns that off. After `anyr claude`, a plain `claude`
//! would then start on an AnyRouter id that Anthropic does not serve. The
//! launcher notes the saved model before the run and puts it back after.

use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The user settings file Claude Code reads.
fn settings_path(env: &BTreeMap<String, String>) -> Option<PathBuf> {
    let var = |k: &str| env.get(k).filter(|v| !v.is_empty());
    let dir = var("CLAUDE_CONFIG_DIR").map(PathBuf::from).or_else(|| {
        var("HOME")
            .or_else(|| var("USERPROFILE"))
            .map(|h| Path::new(h).join(".claude"))
    })?;
    Some(dir.join("settings.json"))
}

/// `text` with its top-level `model` put back to `before` (None removes it).
///
/// None when there is nothing to undo: the model did not change, or the new one
/// is a plain Claude name, which works natively and may be a pick made in
/// another `claude` meanwhile. Only the `model` text changes, so key order and
/// everything else the session saved stay as they are.
fn restored(text: &str, before: Option<&Value>) -> Option<String> {
    let mut want: Value = serde_json::from_str(text).ok()?;
    let root = want.as_object_mut()?;
    let now = root.get("model")?;
    // Gateway ids are `vendor/model` or `@preset/slug`; Claude's own have no `/`.
    if Some(now) == before || !now.as_str()?.contains('/') {
        return None;
    }
    match before {
        Some(v) => root.insert("model".into(), v.clone()),
        None => root.remove("model"),
    };
    // `"model"` can also be a nested key or a string value, so try each one and
    // take the edit that parses to exactly the wanted settings.
    text.match_indices("\"model\"").find_map(|(start, key)| {
        let rest = text[start + key.len()..].trim_start().strip_prefix(':')?;
        let value_at = text.len() - rest.trim_start().len();
        let mut values = serde_json::Deserializer::from_str(&text[value_at..]).into_iter::<Value>();
        values.next()?.ok()?;
        let end = value_at + values.byte_offset();
        let next = match before {
            Some(v) => format!("{}{v}{}", &text[..value_at], &text[end..]),
            None => {
                let (head, tail) = (&text[..start], &text[end..]);
                match tail.trim_start().strip_prefix(',') {
                    Some(tail) => format!("{head}{}", tail.trim_start()),
                    None => {
                        let head = head.trim_end();
                        format!("{}{tail}", head.strip_suffix(',').unwrap_or(head))
                    }
                }
            }
        };
        (serde_json::from_str::<Value>(&next).ok()? == want).then_some(next)
    })
}

/// Replace `path` in one step, keeping its mode and a dotfiles symlink.
fn replace(path: &Path, body: &str) -> std::io::Result<()> {
    use std::io::Write;
    let target = std::fs::canonicalize(path)?;
    let tmp = target.with_extension(format!("json.anyr-{}", std::process::id()));
    let done = crate::config::open_private(&tmp, true).and_then(|mut f| {
        f.write_all(body.as_bytes())?;
        f.set_permissions(std::fs::metadata(&target)?.permissions())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &target)
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Outlive a closed terminal: SIGHUP reaches anyr and the agent together, and
/// the model still has to be put back. A handler, unlike SIG_IGN, is not
/// inherited by the agent. A SIGHUP that was already ignored stays ignored.
#[cfg(unix)]
fn survive_hangup() {
    extern "C" fn ignore(_: libc::c_int) {}
    // SAFETY: the handler does nothing, so it is async-signal-safe.
    unsafe {
        let handler = ignore as *const () as libc::sighandler_t;
        if libc::signal(libc::SIGHUP, handler) == libc::SIG_IGN {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
        }
    }
}

/// Run Claude Code through `run`, then undo a gateway model it saved as the
/// default. A problem here never changes the agent's exit code.
pub fn guard(env: &BTreeMap<String, String>, run: impl FnOnce() -> i32) -> i32 {
    let Some(path) = settings_path(env) else {
        return run();
    };
    let before = match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(v) => v.get("model").cloned(),
            // Unknown state before the run: there is nothing safe to put back.
            Err(_) => return run(),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => return run(),
    };
    #[cfg(unix)]
    survive_hangup();
    let code = run();
    let next = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| restored(&text, before.as_ref()));
    if let Some(next) = next {
        if let Err(e) = replace(&path, &next) {
            eprintln!(
                "anyr: could not restore your default Claude model in {}: {e}",
                path.display()
            );
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_gateway_model_is_removed_wherever_the_key_sits() {
        for (text, want) in [
            (r#"{"model":"a/b"}"#, "{}"),
            (r#"{"model": "a/b", "z": 1}"#, r#"{"z": 1}"#),
            (
                "{\n  \"z\": 1,\n  \"model\": \"a/b\"\n}\n",
                "{\n  \"z\": 1\n}\n",
            ),
            (
                r#"{"z":{"model":"a/b"},"k":"model","model":"a/b","a":1}"#,
                r#"{"z":{"model":"a/b"},"k":"model","a":1}"#,
            ),
        ] {
            assert_eq!(restored(text, None).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn the_earlier_model_comes_back_and_other_keys_keep_their_order() {
        assert_eq!(
            restored(r#"{"z":1,"model":"@preset/x","a":2}"#, Some(&json!("opus"))).as_deref(),
            Some(r#"{"z":1,"model":"opus","a":2}"#)
        );
    }

    #[test]
    fn nothing_changes_without_a_new_gateway_model() {
        let opus = json!("opus");
        let own = json!("a/b");
        for (text, before) in [
            (r#"{"model":"sonnet"}"#, Some(&opus)),
            (r#"{"model":"a/b"}"#, Some(&own)),
            (r#"{"z":1}"#, Some(&opus)),
            ("not json", None),
        ] {
            assert_eq!(restored(text, before), None, "{text}");
        }
    }
}
