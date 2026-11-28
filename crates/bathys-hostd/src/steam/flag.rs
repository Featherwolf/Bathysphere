// SPDX-License-Identifier: GPL-2.0-or-later
//! Steam's debug flag (§4 "Shim", §9.4).
//!
//! Turning `layers.l2` on is a trusted-client setting that the client changes only after it
//! showed the debug-port notice (its warnings come from `health.cdp`: `originCheck` false, or
//! `bind: "any"`). hostd follows the stored setting: on, it creates
//! `.cef-enable-remote-debugging` wherever a Steam directory exists and the flag is missing
//! (bathys-steam's [`DebugFlag`], which records what it created), and records each path in the
//! install manifest **before** creating it (removing the entry again if the file was not created
//! after all); off, it removes only the flags it created, and only when Decky is absent, and
//! drops their manifest entries. A flag hostd creates takes effect at Steam's next start; hostd
//! never restarts Steam for it. Safe mode treats L2 as off without changing the setting, so it
//! leaves the flag alone.

use std::path::Path;

use serde_json::{json, Value};

use bathys_proto::api::{DebugFlagHealth, FlagOwner};
use bathys_steam::cdp::flag::{DebugFlag, FlagChange};

use crate::types::{internal, RpcResult, RpcResultExt};

/// `health.debugFlag`.
pub fn health(flag: &DebugFlag, decky: bool) -> DebugFlagHealth {
    let st = flag.status().unwrap_or_default();
    let present = st.iter().any(|s| s.exists);
    let owner = if st.iter().any(|s| s.exists && s.created_by_us) {
        FlagOwner::Bathysphere
    } else if present && decky {
        FlagOwner::Decky
    } else if present {
        FlagOwner::User
    } else {
        FlagOwner::None
    };
    DebugFlagHealth { present, owner }
}

/// The install-manifest entry of a path hostd created.
pub fn entry(path: &Path) -> Value {
    json!({"path": path.to_string_lossy()})
}

/// Make the flag follow the `layers.l2` setting (blocking).
pub fn sync(flag: &DebugFlag, l2_on: bool, decky: bool, install_manifest: &Path) -> RpcResult<FlagChange> {
    if l2_on {
        let missing: Vec<_> = flag.locations().into_iter().filter(|l| !l.path.exists()).map(|l| l.path).collect();
        for p in &missing {
            manifest::append(install_manifest, entry(p)).map_err(|e| internal(format!("install manifest: {e}")))?;
        }
        let change = flag.enable().rpc();
        // Paths that were not created after all leave the manifest again.
        let created: Vec<_> = change.as_ref().map(|c| c.created.clone()).unwrap_or_default();
        for p in missing.iter().filter(|p| !created.contains(p)) {
            let _ = manifest::remove(install_manifest, &entry(p));
        }
        change
    } else {
        let change = flag.disable(decky).rpc()?;
        for p in &change.removed {
            manifest::remove(install_manifest, &entry(p)).map_err(|e| internal(format!("install manifest: {e}")))?;
        }
        Ok(change)
    }
}

/// `state/install-manifest.json` (§2, §9.4). The spec fixes the file and the shortcut entry, not
/// the container: this reads the forms the installer and other writers use (a JSON array, an
/// object with an `entries` array, or one JSON object per line), keeps the form it finds and
/// creates a JSON array when the file is new. Writes are atomic and never follow a link.
pub mod manifest {
    use std::path::Path;

    use serde_json::Value;

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Form {
        Array,
        Object,
        Lines,
    }

    fn parse(text: &str) -> Option<(Form, Value, Vec<Value>)> {
        let t = text.trim();
        if t.is_empty() {
            return Some((Form::Array, Value::Array(Vec::new()), Vec::new()));
        }
        if let Ok(v) = serde_json::from_str::<Value>(t) {
            return match &v {
                Value::Array(a) => Some((Form::Array, v.clone(), a.clone())),
                Value::Object(m) => match m.get("entries") {
                    Some(Value::Array(a)) => Some((Form::Object, v.clone(), a.clone())),
                    Some(_) => None,
                    None => Some((Form::Lines, Value::Null, vec![v.clone()])),
                },
                _ => None,
            };
        }
        let mut e = Vec::new();
        for l in t.lines().filter(|l| !l.trim().is_empty()) {
            e.push(serde_json::from_str::<Value>(l).ok().filter(Value::is_object)?);
        }
        Some((Form::Lines, Value::Null, e))
    }

    fn read(path: &Path) -> std::io::Result<String> {
        match crate::util::fs::read_limited(path, 16 * 1024 * 1024) {
            Ok(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(e),
        }
    }

    fn write(path: &Path, form: Form, mut doc: Value, entries: Vec<Value>) -> std::io::Result<()> {
        let out = match form {
            Form::Array => format!("{}\n", serde_json::to_string_pretty(&Value::Array(entries)).unwrap_or_default()),
            Form::Object => {
                doc["entries"] = Value::Array(entries);
                format!("{}\n", serde_json::to_string_pretty(&doc).unwrap_or_default())
            }
            Form::Lines => entries.iter().map(|e| format!("{e}\n")).collect(),
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::util::fs::write_atomic(path, out.as_bytes(), 0o600)
    }

    fn unknown() -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "the install manifest is not in a known form")
    }

    /// Append `entry` unless an equal one is there.
    pub fn append(path: &Path, entry: Value) -> std::io::Result<bool> {
        let (form, doc, mut entries) = parse(&read(path)?).ok_or_else(unknown)?;
        if entries.contains(&entry) {
            return Ok(false);
        }
        entries.push(entry);
        write(path, form, doc, entries).map(|()| true)
    }

    /// Remove every entry equal to `entry`; returns how many were removed.
    pub fn remove(path: &Path, entry: &Value) -> std::io::Result<usize> {
        let Some((form, doc, entries)) = parse(&read(path)?) else { return Err(unknown()) };
        let n = entries.iter().filter(|e| *e == entry).count();
        if n == 0 {
            return Ok(0);
        }
        write(path, form, doc, entries.into_iter().filter(|e| e != entry).collect()).map(|()| n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_forms_are_kept() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("install-manifest.json");
        assert!(manifest::append(&p, json!({"path": "/a"})).unwrap());
        assert!(!manifest::append(&p, json!({"path": "/a"})).unwrap());
        assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(&p).unwrap()).unwrap(), json!([{"path": "/a"}]));
        std::fs::write(&p, "{\"version\":1,\"entries\":[{\"shortcut\":5}]}").unwrap();
        manifest::append(&p, json!({"path": "/b"})).unwrap();
        let v: Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        assert_eq!(v, json!({"version": 1, "entries": [{"shortcut": 5}, {"path": "/b"}]}));
        assert_eq!(manifest::remove(&p, &json!({"path": "/b"})).unwrap(), 1);
        std::fs::write(&p, "{\"path\":\"/x\"}\n{\"path\":\"/y\"}\n").unwrap();
        manifest::append(&p, json!({"path": "/z"})).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap().lines().count(), 3);
        std::fs::write(&p, "42").unwrap();
        assert!(manifest::append(&p, json!({"path": "/q"})).is_err(), "an unknown form is not overwritten");
    }

    #[test]
    fn flag_follows_the_setting_and_the_manifest_records_it() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().join("home");
        std::fs::create_dir_all(home.join(".local/share/Steam")).unwrap();
        let state = d.path().join("state");
        let flag = DebugFlag::new(&home, &state);
        let man = state.join("install-manifest.json");
        assert_eq!(health(&flag, false), DebugFlagHealth { present: false, owner: FlagOwner::None });
        let c = sync(&flag, true, false, &man).unwrap();
        assert_eq!(c.created.len(), 1);
        assert!(c.created[0].exists());
        let text = std::fs::read_to_string(&man).unwrap();
        assert!(text.contains(".cef-enable-remote-debugging"));
        assert_eq!(health(&flag, false).owner, FlagOwner::Bathysphere);
        // With Decky installed the flag stays.
        let c = sync(&flag, false, true, &man).unwrap();
        assert!(c.removed.is_empty());
        let c = sync(&flag, false, false, &man).unwrap();
        assert_eq!(c.removed.len(), 1);
        assert!(!std::fs::read_to_string(&man).unwrap().contains("cef-enable"));
        // A flag the user made is never claimed or removed.
        std::fs::write(home.join(".local/share/Steam/.cef-enable-remote-debugging"), b"").unwrap();
        assert_eq!(health(&flag, false).owner, FlagOwner::User);
        assert_eq!(health(&flag, true).owner, FlagOwner::Decky);
        sync(&flag, true, false, &man).unwrap();
        sync(&flag, false, false, &man).unwrap();
        assert!(home.join(".local/share/Steam/.cef-enable-remote-debugging").exists());
    }
}
