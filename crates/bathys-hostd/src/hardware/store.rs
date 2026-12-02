// SPDX-License-Identifier: GPL-2.0-or-later
//! `state/hardware.json` (§2, §11.8): each plugin's `system.profiles` rules, and the restore
//! records of the knobs whose lease end writes a recorded value back (`governor` and a
//! steamos-manager fan, §4), so a hostd that died while a plugin held one restores it at its next
//! start.
//!
//! Written atomically (0600). Loading fails closed: a file that cannot be parsed is moved aside
//! to `hardware.json.corrupt-<ms>` and hostd starts with no rules; a plugin whose stored rules no
//! longer pass `system.profiles.set` validation (the params' shape and
//! [`super::rules::check_ac_only`]) loses them.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use bathys_proto::hardware::Knob;
use bathys_proto::rpc::broker::{HardwareRule, ProfilesSetParams, Validate};

use crate::types::PluginId;

/// The `schema` value.
pub const SCHEMA: &str = "bathysphere.hardware/1";
/// The largest `hardware.json` read (64 KiB of rules per plugin; a hostile file cannot exhaust
/// memory).
pub const MAX_BYTES: u64 = 8 * 1024 * 1024;

/// The value a knob had before a plugin's first write, and the plugin's last value (§4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreRecord {
    /// The lease holder that wrote.
    pub plugin: PluginId,
    /// What to write back at lease end.
    pub before: String,
    /// The holder's last value: the knob is restored only while it still holds this.
    pub last: String,
}

/// The document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareFile {
    /// [`SCHEMA`].
    pub schema: String,
    /// Rules per plugin.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub rules: BTreeMap<PluginId, Vec<HardwareRule>>,
    /// Restore records per knob.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub restore: BTreeMap<Knob, RestoreRecord>,
}

impl Default for HardwareFile {
    fn default() -> HardwareFile {
        HardwareFile { schema: SCHEMA.to_owned(), rules: BTreeMap::new(), restore: BTreeMap::new() }
    }
}

/// What [`load`] found.
#[derive(Debug, Clone, PartialEq)]
pub enum Loaded {
    /// Read.
    Ok,
    /// No file yet.
    Fresh,
    /// Unreadable; moved aside.
    Corrupt {
        /// Where it went.
        moved_to: PathBuf,
        /// Why.
        error: String,
    },
}

fn parse(bytes: &[u8]) -> Result<HardwareFile, String> {
    let f: HardwareFile = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    if f.schema != SCHEMA {
        return Err(format!("unknown schema `{}`", f.schema));
    }
    Ok(f)
}

/// Load `path` (module docs). `now_ms` names a moved-aside file.
pub fn load(path: &Path, now_ms: u64) -> (HardwareFile, Loaded) {
    let bytes = match crate::util::fs::read_limited(path, MAX_BYTES) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (HardwareFile::default(), Loaded::Fresh),
        Err(e) => return (HardwareFile::default(), move_aside(path, now_ms, e.to_string())),
    };
    match parse(&bytes) {
        Ok(mut f) => {
            f.rules.retain(|plugin, rules| {
                let ok = ProfilesSetParams { rules: rules.clone() }.validate().is_ok()
                    && super::rules::check_ac_only(rules).is_ok();
                if !ok {
                    tracing::error!(%plugin, "stored hardware rules are invalid; dropped");
                }
                ok
            });
            f.restore.retain(|k, _| matches!(k, Knob::Governor | Knob::Fan));
            (f, Loaded::Ok)
        }
        Err(error) => (HardwareFile::default(), move_aside(path, now_ms, error)),
    }
}

fn move_aside(path: &Path, now_ms: u64, error: String) -> Loaded {
    let moved_to = path.with_file_name(format!("hardware.json.corrupt-{now_ms}"));
    if let Err(e) = std::fs::rename(path, &moved_to) {
        tracing::error!(error = %e, "cannot move the unreadable hardware.json aside");
    }
    tracing::error!(file = %moved_to.display(), %error, "hardware.json is unreadable; moved aside, starting with no rules");
    Loaded::Corrupt { moved_to, error }
}

/// Write `f` to `path` atomically (0600).
pub fn save(path: &Path, f: &HardwareFile) -> std::io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(f).map_err(std::io::Error::other)?;
    bytes.push(b'\n');
    crate::util::fs::write_atomic(path, &bytes, 0o600)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn round_trip_and_fail_closed() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("hardware.json");
        assert_eq!(load(&p, 1).1, Loaded::Fresh);
        let mut f = HardwareFile::default();
        let id = PluginId::new("io.example.store.a").unwrap();
        let rules: Vec<HardwareRule> =
            serde_json::from_value(json!([{"id": "game", "when": {"app": 570}, "set": {"fan": "max"}}])).unwrap();
        f.rules.insert(id.clone(), rules);
        f.restore.insert(
            Knob::Governor,
            RestoreRecord { plugin: id.clone(), before: "schedutil".into(), last: "performance".into() },
        );
        save(&p, &f).unwrap();
        assert_eq!(load(&p, 2), (f, Loaded::Ok));

        // Invalid stored rules (two with the same `when`) are dropped, not half-applied.
        std::fs::write(
            &p,
            serde_json::to_vec(&json!({"schema": SCHEMA, "rules": {"io.example.store.a": [
                {"id": "a", "when": {}, "set": {"fan": "max"}},
                {"id": "b", "when": {}, "set": {"fan": "auto"}}]}}))
            .unwrap(),
        )
        .unwrap();
        assert!(load(&p, 3).0.rules.is_empty());
        // So are rules that set `minPerfPct` outside a `power: "ac"` rule (§11.8).
        std::fs::write(
            &p,
            serde_json::to_vec(&json!({"schema": SCHEMA, "rules": {
                "io.example.store.a": [{"id": "a", "when": {}, "set": {"cpuLimits": {"minPerfPct": 20}}}],
                "io.example.store.b": [{"id": "a", "when": {"power": "ac"}, "set": {"cpuLimits": {"minPerfPct": 20}}}]}}))
            .unwrap(),
        )
        .unwrap();
        let kept: Vec<String> = load(&p, 3).0.rules.keys().map(|k| k.as_str().to_owned()).collect();
        assert_eq!(kept, ["io.example.store.b"]);

        std::fs::write(&p, b"{not json").unwrap();
        let (f, how) = load(&p, 4);
        assert_eq!(f, HardwareFile::default());
        assert!(matches!(how, Loaded::Corrupt { .. }));
        assert!(d.path().join("hardware.json.corrupt-4").exists());
    }
}
