// SPDX-License-Identifier: GPL-2.0-or-later
//! `state/state.json` (§2, §4): host settings, the enabled set, grants, consent records,
//! openUrl approvals, hardware confirms, Home's shortcut appid, plugin setting values.
//!
//! The document is [`bathys_proto::api::StateFile`] (shared with the CLI) plus hostd's
//! [`StateExt`] fields, stored side by side in one JSON object. Writes are atomic
//! ([`crate::util::fs::write_atomic`], mode 0600) and transactional: [`StateStore::update`]
//! applies a closure to a copy, writes it, and only then makes it current, so a failed write
//! leaves memory and disk unchanged.
//!
//! Loading fails closed: a missing file is a fresh install (defaults, a new rollout seed); a
//! file that cannot be parsed is moved aside to `state.json.corrupt-<ms>` and hostd starts with
//! defaults, which grant nothing and enable nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use bathys_proto::api::StateFile;
use bathys_proto::hardware::Knob;

use crate::types::{internal, AppId, Permission, PluginId, RpcResult};
use crate::util::{fs as ufs, random};

/// Largest `state.json` hostd reads (a hostile or corrupt file cannot exhaust memory).
pub const MAX_STATE_BYTES: u64 = 8 * 1024 * 1024;

/// Hardware confirms a plugin has accepted (§4 "Hardware confirms"): needed once per plugin
/// version; a new version starts empty.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareConfirms {
    /// The plugin version the confirms were given for.
    pub version: String,
    /// Knobs confirmed (`fan`, `chargeBehaviour`, `chargeLimit`).
    pub knobs: BTreeSet<Knob>,
}

/// hostd's fields of `state.json` beyond [`StateFile`]. Each is written only when non-empty, so
/// a state file without them stays readable as a plain `StateFile`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct StateExt {
    /// Plugin setting values the user changed (§3.2 `settings`; defaults are not stored).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub plugin_settings: BTreeMap<PluginId, Map<String, Value>>,
    /// Remembered hardware confirms (§4).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub hardware_confirms: BTreeMap<PluginId, HardwareConfirms>,
    /// Plugins suspended after 5 crashes in 10 minutes (§4), until the user enables them again.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub suspended: BTreeSet<PluginId>,
    /// Plugins whose `steam.call`/`steam.store.get` the crash breaker suspended (§4), until the
    /// user re-enables them on the plugin page.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub shim_calls_suspended: BTreeSet<PluginId>,
}

/// The keys [`StateExt`] occupies in the JSON object.
const EXT_KEYS: [&str; 4] = ["pluginSettings", "hardwareConfirms", "suspended", "shimCallsSuspended"];

/// The whole `state.json` document.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StateDoc {
    /// The shared part (settings, enabled, granted, consented, openUrl approvals, Home appid).
    pub file: StateFile,
    /// hostd's part.
    pub ext: StateExt,
}

impl StateDoc {
    /// Parse a document (strict: unknown keys are errors).
    pub fn from_json(bytes: &[u8]) -> Result<StateDoc, String> {
        let v: Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        let Value::Object(mut obj) = v else { return Err("state.json is not an object".into()) };
        let mut ext = Map::new();
        for k in EXT_KEYS {
            if let Some(v) = obj.remove(k) {
                ext.insert(k.to_owned(), v);
            }
        }
        let file: StateFile = serde_json::from_value(Value::Object(obj)).map_err(|e| e.to_string())?;
        let ext: StateExt = serde_json::from_value(Value::Object(ext)).map_err(|e| e.to_string())?;
        Ok(StateDoc { file, ext })
    }

    /// Serialize (pretty, stable key order).
    pub fn to_json(&self) -> Result<Vec<u8>, String> {
        let Value::Object(mut obj) = serde_json::to_value(&self.file).map_err(|e| e.to_string())? else {
            return Err("StateFile did not serialize to an object".into());
        };
        if let Value::Object(ext) = serde_json::to_value(&self.ext).map_err(|e| e.to_string())? {
            obj.extend(ext);
        }
        let mut out = serde_json::to_vec_pretty(&Value::Object(obj)).map_err(|e| e.to_string())?;
        out.push(b'\n');
        Ok(out)
    }

    /// Is `id` in the enabled set?
    pub fn is_enabled(&self, id: &PluginId) -> bool {
        self.file.enabled.contains(id)
    }

    /// Add `id` to or remove it from the enabled set (kept sorted, no duplicates).
    pub fn set_enabled(&mut self, id: &PluginId, on: bool) {
        self.file.enabled.retain(|e| e != id);
        if on {
            self.file.enabled.push(id.clone());
            self.file.enabled.sort();
        }
    }

    /// Granted permissions of `id` (empty when none).
    pub fn granted(&self, id: &PluginId) -> Vec<Permission> {
        self.file.granted.get(id).cloned().unwrap_or_default()
    }

    /// Replace the grants of `id` and record the version whose consent fields they cover (§4).
    pub fn set_consent(&mut self, id: &PluginId, version: &semver::Version, granted: Vec<Permission>) {
        let mut granted = granted;
        granted.sort();
        granted.dedup();
        self.file.granted.insert(id.clone(), granted);
        self.file.consented.insert(id.clone(), version.to_string());
    }

    /// Has `id` a remembered openUrl approval for `host` (§5.3)?
    pub fn url_approved(&self, id: &PluginId, host: &str) -> bool {
        self.file.open_url_approvals.get(id).is_some_and(|h| h.iter().any(|x| x.eq_ignore_ascii_case(host)))
    }

    /// Remember an openUrl approval (Home or overlay only, §5.3).
    pub fn approve_url(&mut self, id: &PluginId, host: &str) {
        let hosts = self.file.open_url_approvals.entry(id.clone()).or_default();
        if !hosts.iter().any(|x| x.eq_ignore_ascii_case(host)) {
            hosts.push(host.to_ascii_lowercase());
            hosts.sort();
        }
    }

    /// Forget everything about `id` (uninstall): enabled, grants, consent, approvals, settings,
    /// confirms, suspensions.
    pub fn forget_plugin(&mut self, id: &PluginId) {
        self.set_enabled(id, false);
        self.file.granted.remove(id);
        self.file.consented.remove(id);
        self.file.open_url_approvals.remove(id);
        self.ext.plugin_settings.remove(id);
        self.ext.hardware_confirms.remove(id);
        self.ext.suspended.remove(id);
        self.ext.shim_calls_suspended.remove(id);
    }

    /// Home's shortcut appid (§8.3).
    pub fn home_appid(&self) -> Option<AppId> {
        self.file.home_appid
    }
}

/// What happened while loading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadOutcome {
    /// The file was read.
    Loaded,
    /// No file: defaults.
    Fresh,
    /// The file could not be parsed and was moved to `moved_to`; defaults are in use.
    Corrupt {
        /// Where the bad file went.
        moved_to: PathBuf,
        /// Why it was refused.
        error: String,
    },
}

/// The live `state.json`.
#[derive(Debug)]
pub struct StateStore {
    path: PathBuf,
    doc: Mutex<StateDoc>,
}

impl StateStore {
    /// Load `path` (see the module docs), generate `rollout.installSeed` if it is missing, and
    /// write the file if anything was created. `now_ms` names a moved-aside corrupt file.
    pub fn load(path: &Path, now_ms: u64) -> std::io::Result<(StateStore, LoadOutcome)> {
        let (mut doc, outcome) = match ufs::read_limited(path, MAX_STATE_BYTES) {
            Ok(bytes) => match StateDoc::from_json(&bytes) {
                Ok(doc) => (doc, LoadOutcome::Loaded),
                Err(error) => {
                    let moved_to = path.with_file_name(format!("state.json.corrupt-{now_ms}"));
                    std::fs::rename(path, &moved_to)?;
                    tracing::error!(file = %moved_to.display(), %error, "state.json is corrupt; moved aside, starting with defaults");
                    (StateDoc::default(), LoadOutcome::Corrupt { moved_to, error })
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (StateDoc::default(), LoadOutcome::Fresh),
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                let moved_to = path.with_file_name(format!("state.json.corrupt-{now_ms}"));
                std::fs::rename(path, &moved_to)?;
                (StateDoc::default(), LoadOutcome::Corrupt { moved_to, error: e.to_string() })
            }
            Err(e) => return Err(e),
        };
        let seed_missing = doc
            .file
            .settings
            .rollout
            .install_seed
            .as_deref()
            .is_none_or(|s| bathys_proto::store::parse_install_seed(s).is_err());
        if seed_missing {
            let seed = random::try_bytes::<{ bathys_proto::store::INSTALL_SEED_BYTES }>()?;
            doc.file.settings.rollout.install_seed = Some(bathys_proto::store::format_install_seed(&seed));
        }
        let store = StateStore { path: path.to_owned(), doc: Mutex::new(doc) };
        if seed_missing || outcome != LoadOutcome::Loaded {
            store.update(|_| Ok(())).map_err(|e| std::io::Error::other(e.message))?;
        }
        Ok((store, outcome))
    }

    /// Where the file lives.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, StateDoc> {
        self.doc.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// A copy of the current document.
    pub fn snapshot(&self) -> StateDoc {
        self.lock().clone()
    }

    /// Read without copying everything.
    pub fn read<R>(&self, f: impl FnOnce(&StateDoc) -> R) -> R {
        f(&self.lock())
    }

    /// Change the document: `f` edits a copy and may refuse with an error (nothing changes);
    /// the copy is written atomically and then becomes current. A write failure is
    /// `EINTERNAL` and leaves memory and disk unchanged. Holds the lock for the write, so
    /// updates are serialized; keep `f` short and never call back into the store from it.
    pub fn update<R>(&self, f: impl FnOnce(&mut StateDoc) -> RpcResult<R>) -> RpcResult<R> {
        let mut guard = self.lock();
        let mut next = guard.clone();
        let r = f(&mut next)?;
        let bytes = next.to_json().map_err(|e| internal(format!("cannot serialize state.json: {e}")))?;
        ufs::write_atomic(&self.path, &bytes, bathys_proto::paths::SECRET_FILE_MODE)
            .map_err(|e| internal(format!("cannot write state.json: {e}")))?;
        *guard = next;
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bathys_proto::api::HostSettings;

    fn id(s: &str) -> PluginId {
        PluginId::new(s).unwrap()
    }

    #[test]
    fn fresh_load_creates_file_with_seed() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("state.json");
        let (s, o) = StateStore::load(&p, 1).unwrap();
        assert_eq!(o, LoadOutcome::Fresh);
        let seed = s.read(|d| d.file.settings.rollout.install_seed.clone()).unwrap();
        assert_eq!(seed.len(), 64);
        // Reload keeps the seed and parses as a plain StateFile (no ext keys written).
        let bytes = std::fs::read(&p).unwrap();
        let plain: StateFile = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(plain.settings.rollout.install_seed.as_deref(), Some(seed.as_str()));
        let (s2, o2) = StateStore::load(&p, 2).unwrap();
        assert_eq!(o2, LoadOutcome::Loaded);
        assert_eq!(s2.snapshot(), s.snapshot());
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(&p).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn corrupt_file_is_moved_aside_fail_closed() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("state.json");
        std::fs::write(&p, br#"{"enabled":["io.example.a.b"],"granted":{"io.example.a.b":["storage"]},"bogus":1}"#)
            .unwrap();
        let (s, o) = StateStore::load(&p, 42).unwrap();
        assert!(matches!(o, LoadOutcome::Corrupt { .. }));
        assert!(d.path().join("state.json.corrupt-42").exists());
        assert!(s.read(|d| d.file.enabled.is_empty() && d.file.granted.is_empty()));
    }

    #[test]
    fn update_round_trips_ext_fields() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("state.json");
        let (s, _) = StateStore::load(&p, 1).unwrap();
        let a = id("io.example.a.b");
        s.update(|d| {
            d.set_enabled(&a, true);
            d.set_consent(&a, &semver::Version::new(1, 2, 0), vec![Permission::Storage, Permission::Storage]);
            d.approve_url(&a, "Example.COM");
            d.ext.suspended.insert(a.clone());
            d.ext
                .hardware_confirms
                .insert(a.clone(), HardwareConfirms { version: "1.2.0".into(), knobs: [Knob::Fan].into() });
            d.ext.plugin_settings.entry(a.clone()).or_default().insert("k".into(), Value::Bool(true));
            Ok(())
        })
        .unwrap();
        let (s2, _) = StateStore::load(&p, 2).unwrap();
        let doc = s2.snapshot();
        assert!(doc.is_enabled(&a));
        assert_eq!(doc.granted(&a), vec![Permission::Storage]);
        assert!(doc.url_approved(&a, "example.com"));
        assert!(doc.ext.suspended.contains(&a));
        assert_eq!(doc.ext.hardware_confirms[&a].knobs.len(), 1);
        s2.update(|d| {
            d.forget_plugin(&a);
            Ok(())
        })
        .unwrap();
        assert_eq!(s2.snapshot().ext, StateExt::default());
    }

    #[test]
    fn refused_update_changes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("state.json");
        let (s, _) = StateStore::load(&p, 1).unwrap();
        let before = std::fs::read(&p).unwrap();
        let r: RpcResult<()> = s.update(|d| {
            d.file.settings = HostSettings { developer_mode: true, ..d.file.settings.clone() };
            Err(crate::types::rpc_err(crate::types::ErrorCode::Einval, "no"))
        });
        assert!(r.is_err());
        assert!(!s.read(|d| d.file.settings.developer_mode));
        assert_eq!(std::fs::read(&p).unwrap(), before);
    }
}
