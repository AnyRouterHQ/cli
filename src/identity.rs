//! Who each saved account is, kept from the last good `/v1/me` and `/v1/key`
//! so a screen can name an account before the gateway answers, or when it is
//! down. It lives beside the config file but never inside it: the TypeScript
//! CLI reads that file, and display data does not belong there. An entry is
//! keyed by profile name and a short hash of its key, so a new key on the same
//! profile never shows the old owner, and no key is written to the file.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

const FILE: &str = "identity-cache.json";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Identity {
    pub email: Option<String>,
    pub username: Option<String>,
    pub key_name: Option<String>,
}

impl Identity {
    /// The one name that says who this is: the email, else the username.
    pub fn who(&self) -> Option<&str> {
        self.email
            .as_deref()
            .or(self.username.as_deref())
            .filter(|s| !s.is_empty())
    }

    /// Fields `newer` knows replace ours; a field it lacks is kept, so a
    /// failed key lookup does not forget the key's name.
    fn merged(&self, newer: &Identity) -> Identity {
        Identity {
            email: newer.email.clone().or_else(|| self.email.clone()),
            username: newer.username.clone().or_else(|| self.username.clone()),
            key_name: newer.key_name.clone().or_else(|| self.key_name.clone()),
        }
    }
}

fn path(config_path: &Path) -> PathBuf {
    config_path.with_file_name(FILE)
}

/// Who an account is to the lookups: its profile name and a short hash of its
/// key, so an answer is only ever kept for the account it was asked for.
pub(crate) fn entry(profile: &str, key: &str) -> String {
    let hash = Sha256::digest(key.as_bytes());
    let short: String = hash.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{profile}#{short}")
}

fn text(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// What is saved for every account, read once.
#[derive(Debug, Default)]
pub struct Store(BTreeMap<String, Identity>);

impl Store {
    pub fn read(config_path: &Path) -> Store {
        let Ok(raw) = std::fs::read_to_string(path(config_path)) else {
            return Store::default();
        };
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(&raw) else {
            return Store::default();
        };
        Store(
            map.into_iter()
                .map(|(k, v)| {
                    let id = Identity {
                        email: text(&v, "email"),
                        username: text(&v, "username"),
                        key_name: text(&v, "key_name"),
                    };
                    (k, id)
                })
                .collect(),
        )
    }

    pub fn get(&self, profile: &str, key: Option<&str>) -> Option<Identity> {
        self.0.get(&entry(profile, key?)).cloned()
    }
}

/// Save what the gateway said about `profile`'s key. A write that fails is
/// dropped: this is a cache.
pub fn remember(config_path: &Path, profile: &str, key: &str, id: &Identity) {
    let mut store = Store::read(config_path).0;
    let name = entry(profile, key);
    let merged = store
        .get(&name)
        .map_or_else(|| id.clone(), |old| old.merged(id));
    store.insert(name, merged);
    let doc: serde_json::Map<String, Value> = store
        .into_iter()
        .map(|(k, v)| {
            let body = json!({ "email": v.email, "username": v.username, "key_name": v.key_name });
            (k, body)
        })
        .collect();
    crate::launch_cache::write_json(&path(config_path), &Value::Object(doc));
}

/// How an account reads where accounts are listed: who it is, then the key's
/// name and the masked key. The profile name leads only when it says
/// something (not `default`, or another account has the same owner).
pub fn label(profile: &str, id: Option<&Identity>, key_masked: &str, name_it: bool) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if name_it || id.and_then(Identity::who).is_none() {
        parts.push(profile);
    }
    if let Some(id) = id {
        parts.extend(id.who());
        parts.extend(id.key_name.as_deref().filter(|s| !s.is_empty()));
    }
    parts.push(key_masked);
    parts.join(" · ")
}

/// Whether `profile` should be named next to its identity.
pub fn name_profile(profile: &str, id: Option<&Identity>, others: &[Option<&Identity>]) -> bool {
    let who = id.and_then(Identity::who);
    profile != "default" || who.is_some_and(|w| others.iter().flatten().any(|o| o.who() == Some(w)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(email: &str, key: &str) -> Identity {
        Identity {
            email: Some(email.into()),
            username: None,
            key_name: Some(key.into()),
        }
    }

    #[test]
    fn a_saved_identity_comes_back_for_its_key_only_and_the_key_is_never_written() {
        let dir = std::env::temp_dir().join(format!("anyr-identity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let config = dir.join("config.yaml");
        remember(
            &config,
            "default",
            "sk-ar-v1-secretsecret",
            &id("a@b.c", "laptop"),
        );
        let store = Store::read(&config);
        assert_eq!(
            store.get("default", Some("sk-ar-v1-secretsecret")),
            Some(id("a@b.c", "laptop"))
        );
        // WHY: a new key on the same profile must not show the old owner.
        assert_eq!(store.get("default", Some("sk-ar-v1-other")), None);
        let raw = std::fs::read_to_string(dir.join(FILE)).unwrap();
        assert!(!raw.contains("secret"), "{raw}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_key_lookup_keeps_the_key_name_already_known() {
        let old = id("a@b.c", "laptop");
        let newer = Identity {
            email: Some("a@b.c".into()),
            ..Identity::default()
        };
        assert_eq!(old.merged(&newer).key_name.as_deref(), Some("laptop"));
    }

    #[test]
    fn labels_lead_with_who_and_name_the_profile_only_when_it_helps() {
        let me = id("a@b.c", "laptop");
        assert_eq!(
            label("default", Some(&me), "sk-ar-v1-…", false),
            "a@b.c · laptop · sk-ar-v1-…"
        );
        assert_eq!(
            label("work", Some(&me), "sk-ar-v1-…", true),
            "work · a@b.c · laptop · sk-ar-v1-…"
        );
        assert_eq!(
            label("default", None, "sk-ar-v1-…", false),
            "default · sk-ar-v1-…"
        );
        assert!(name_profile("work", Some(&me), &[]));
        assert!(!name_profile("default", Some(&me), &[None]));
        assert!(name_profile("default", Some(&me), &[Some(&me)]));
    }
}
