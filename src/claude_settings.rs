//! Keep a gateway model out of Claude Code's own default.
//!
//! `/model` inside Claude Code saves its pick to the user `settings.json`, and
//! no flag or variable turns that off. After `anyr claude`, a plain `claude`
//! would then start on an AnyRouter id that Anthropic does not serve. The
//! launcher notes the saved model before the run and puts it back after. The
//! note is also kept on disk, for overlapping and killed sessions.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const BOM: char = '\u{feff}';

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

/// The `/model` rows the user keeps in their own settings file.
pub(crate) fn own_picker(env: &BTreeMap<String, String>) -> Option<Value> {
    user_setting(env, "modelPicker")
}

/// Whether the user turned on the `anyrouter` plugin of some marketplace.
pub(crate) fn has_anyrouter_plugin(env: &BTreeMap<String, String>) -> bool {
    let plugins = user_setting(env, "enabledPlugins");
    plugins
        .as_ref()
        .and_then(Value::as_object)
        .is_some_and(|p| {
            p.iter()
                .any(|(id, on)| id.starts_with("anyrouter@") && *on == true)
        })
}

fn user_setting(env: &BTreeMap<String, String>, key: &str) -> Option<Value> {
    let text = std::fs::read_to_string(settings_path(env)?).ok()?;
    let mut settings: Value = serde_json::from_str(text.trim_start_matches(BOM)).ok()?;
    settings.as_object_mut()?.remove(key)
}

/// Gateway ids are `vendor/model` or `@preset/slug`. Claude's own names have no
/// `/`, and a Bedrock ARN, which has one, works natively.
fn is_gateway(model: &Value) -> bool {
    model
        .as_str()
        .is_some_and(|m| m.contains('/') && !m.starts_with("arn:"))
}

/// The top-level `model` of settings `text`. None when `text` cannot be parsed;
/// an empty file has no model.
fn model_in(text: &str) -> Option<Option<Value>> {
    let text = text.trim_start_matches(BOM).trim();
    if text.is_empty() {
        return Some(None);
    }
    let settings: Value = serde_json::from_str(text).ok()?;
    Some(settings.get("model").cloned())
}

/// `text` with its top-level `model` put back to `before` (None removes it).
///
/// None when there is nothing to undo: the model did not change, or the new one
/// is a plain Claude name, which works natively and may be a pick made in
/// another `claude` meanwhile. Only the `model` text changes, so key order and
/// everything else the session saved stay as they are.
fn restored(text: &str, before: Option<&Value>) -> Option<String> {
    if let Some(body) = text.strip_prefix(BOM) {
        return restored(body, before).map(|next| format!("{BOM}{next}"));
    }
    let mut want: Value = serde_json::from_str(text).ok()?;
    let root = want.as_object_mut()?;
    let now = root.get("model")?;
    if Some(now) == before || !is_gateway(now) {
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
pub(crate) fn replace(path: &Path, body: &str) -> std::io::Result<()> {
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

/// The user's model from before the running `anyr claude` sessions, on disk so
/// overlapping sessions agree on it and the next run can repair after a kill.
///
/// A session writes it when the settings hold no gateway id, or when there is
/// none yet. The last session to exit cleanly removes it. Each holds a shared
/// lock on the `.lock` file while it runs, which the OS drops for a killed one.
/// That file is never deleted.
struct Record {
    lock: std::fs::File,
    file: PathBuf,
}

impl Record {
    fn open(env: &BTreeMap<String, String>, settings: &Path) -> Option<Self> {
        let dir = crate::autoupdate::state_dir(env).join("claude-model");
        crate::config::ensure_private_dir(&dir).ok()?;
        let key = Sha256::digest(settings.as_os_str().as_encoded_bytes());
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(format!("{key:x}.lock")))
            .ok()?;
        lock.lock_shared().ok()?;
        let file = dir.join(format!("{key:x}.json"));
        Some(Self { lock, file })
    }

    /// None when there is no record; `Some(None)` when there was no model.
    fn read(&self) -> Option<Option<Value>> {
        model_in(&std::fs::read_to_string(&self.file).ok()?)
    }

    fn write(&self, model: Option<&Value>) {
        let body = model.map_or_else(|| json!({}), |m| json!({ "model": m }));
        let tmp = self
            .file
            .with_extension(format!("tmp-{}", std::process::id()));
        let done = crate::config::write_private(&tmp, body.to_string().as_bytes())
            .and_then(|()| std::fs::rename(&tmp, &self.file));
        if done.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }

    /// Remove the record unless another session still needs it.
    fn close(self) {
        if self.lock.unlock().is_ok() && self.lock.try_lock().is_ok() {
            let _ = std::fs::remove_file(&self.file);
        }
    }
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
    // Locked before the settings are read, so no exit can slip in between.
    let record = Record::open(env, &path);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(_) => return run(),
    };
    // Unknown state before the run: there is nothing safe to put back.
    let Some(now) = model_in(&text) else {
        return run();
    };
    if let Some(record) = &record {
        // A gateway id here may be another session's pick, so a record wins.
        if !now.as_ref().is_some_and(is_gateway) || record.read().is_none() {
            record.write(now.as_ref());
        }
    }
    #[cfg(unix)]
    survive_hangup();
    let code = run();
    // The record can be newer than `now`: a later session saw a plain pick.
    let before = record.as_ref().and_then(Record::read).unwrap_or(now);
    let next = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| restored(&text, before.as_ref()));
    if let Some(next) = next {
        if let Err(e) = replace(&path, &next) {
            // Not `eprintln!`, which panics on a closed terminal. The record
            // stays, so the next run can try again.
            use std::io::Write;
            let _ = writeln!(
                std::io::stderr(),
                "anyr: could not restore your default Claude model in {}: {e}",
                path.display()
            );
            return code;
        }
    }
    if let Some(record) = record {
        record.close();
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
    fn a_byte_order_mark_stays() {
        assert_eq!(
            restored("\u{feff}{\"model\":\"a/b\"}", Some(&json!("opus"))).as_deref(),
            Some("\u{feff}{\"model\":\"opus\"}")
        );
    }

    #[test]
    fn a_bedrock_arn_is_not_a_gateway_model() {
        let arn = "arn:aws:bedrock:us-east-1:1:inference-profile/x";
        let text = format!(r#"{{"model":"{arn}"}}"#);
        assert_eq!(restored(&text, Some(&json!("opus"))), None);
        assert_eq!(
            restored(r#"{"model":"a/b"}"#, Some(&json!(arn))),
            Some(format!(r#"{{"model":"{arn}"}}"#))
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
