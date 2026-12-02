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

use bathys_doctor::install_manifest as manifest;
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

#[cfg(test)]
mod tests {
    use super::*;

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
