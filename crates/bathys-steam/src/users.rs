// SPDX-License-Identifier: GPL-2.0-or-later
//! Steam accounts known on this device, from `<root>/config/loginusers.vdf`:
//!
//! ```text
//! "users"
//! {
//!     "76561198000000001"
//!     {
//!         "AccountName"   "alice"
//!         "PersonaName"   "Alice"
//!         "MostRecent"    "1"
//!         "Timestamp"     "1700000000"
//!         ...
//!     }
//! }
//! ```
//!
//! The current user is, in order: the `ActiveUser` of the `ActiveProcess` section in Steam's
//! `registry.vdf` (set while Steam runs with someone logged in, when its `pid` is alive), else
//! the entry with `MostRecent` = 1, else the one with the newest `Timestamp`. An entry with
//! neither `MostRecent` nor a `Timestamp` never logged in and is not picked by the fallbacks:
//! Bazzite's `steam-tweaks` seeds `loginusers.vdf` with such a placeholder
//! (`"76561202255233022" { "AccountName" "bazzite-setup" }`) so Steam runs its first-run setup.

use std::path::Path;

use serde::{Serialize, Serializer};

use crate::error::Result;
use crate::fsutil::read_text_vdf_opt;
use crate::paths::SteamRoot;
use crate::vdf::text::Object;

/// SteamID64 of account id 0 in the public universe, individual account type.
pub const STEAMID64_INDIVIDUAL_BASE: u64 = 0x0110_0001_0000_0000;

/// Account id (the low 32 bits) of a SteamID64; this is the `userdata/<accountid>` folder name.
pub fn account_id_from_steamid64(steamid: u64) -> u32 {
    (steamid & 0xFFFF_FFFF) as u32
}

/// SteamID64 of an individual account in the public universe.
pub fn steamid64_from_account_id(account_id: u32) -> u64 {
    STEAMID64_INDIVIDUAL_BASE | u64::from(account_id)
}

/// True for a SteamID64 of an individual account (account type 1) in the public universe (1).
pub fn is_individual_steamid64(steamid: u64) -> bool {
    steamid >> 56 == 1 && (steamid >> 52) & 0xF == 1 && account_id_from_steamid64(steamid) != 0
}

fn as_string<S: Serializer>(v: &u64, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.serialize_str(&v.to_string())
}

/// One entry of `loginusers.vdf`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginUser {
    /// SteamID64 (serialized as a decimal string: it does not fit in a JS number).
    #[serde(serialize_with = "as_string")]
    pub steamid: u64,
    /// Account id, the `userdata/<id>` folder name.
    pub account_id: u32,
    /// Login name.
    pub account_name: String,
    /// Display name.
    pub persona_name: String,
    /// `MostRecent` = 1.
    pub most_recent: bool,
    /// `Timestamp` (last login), Unix seconds.
    pub timestamp: Option<u64>,
    /// `AllowAutoLogin` = 1.
    pub allow_auto_login: bool,
    /// `WantsOfflineMode` = 1.
    pub wants_offline_mode: bool,
}

/// The `steam.user.current` result (SPEC §5.3): `{steamid, persona}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CurrentUser {
    /// SteamID64 as a decimal string.
    pub steamid: String,
    /// Persona (display) name.
    pub persona: String,
}

impl From<&LoginUser> for CurrentUser {
    fn from(u: &LoginUser) -> Self {
        CurrentUser { steamid: u.steamid.to_string(), persona: u.persona_name.clone() }
    }
}

fn flag(o: &Object, key: &str) -> bool {
    o.get_parsed::<u64>(key).is_some_and(|v| v != 0)
}

/// Parse `loginusers.vdf`. Entries whose key is not an individual SteamID64 are skipped.
pub fn parse_login_users(doc: &Object) -> Vec<LoginUser> {
    let Some(users) = doc.get_object("users") else { return Vec::new() };
    users
        .iter()
        .filter_map(|(key, value)| {
            let steamid: u64 = key.trim().parse().ok()?;
            if !is_individual_steamid64(steamid) {
                return None;
            }
            let o = value.as_object()?;
            Some(LoginUser {
                steamid,
                account_id: account_id_from_steamid64(steamid),
                account_name: o.get_str("AccountName").unwrap_or_default().to_owned(),
                persona_name: o.get_str("PersonaName").unwrap_or_default().to_owned(),
                most_recent: flag(o, "MostRecent"),
                timestamp: o.get_parsed("Timestamp"),
                allow_auto_login: flag(o, "AllowAutoLogin"),
                wants_offline_mode: flag(o, "WantsOfflineMode"),
            })
        })
        .collect()
}

/// All users from `<root>/config/loginusers.vdf` (empty if the file is missing).
pub fn login_users(root: &SteamRoot) -> Result<Vec<LoginUser>> {
    Ok(read_text_vdf_opt(&root.loginusers_vdf())?.map(|d| parse_login_users(&d)).unwrap_or_default())
}

/// The `ActiveProcess` section of `registry.vdf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveProcess {
    /// `ActiveUser`: account id of the logged-in user, 0 when nobody is logged in.
    pub active_user: u32,
    /// `pid` of the Steam client that wrote it.
    pub pid: Option<u32>,
}

fn find_object<'a>(o: &'a Object, key: &str, depth: usize) -> Option<&'a Object> {
    if let Some(found) = o.get_object(key) {
        return Some(found);
    }
    if depth == 0 {
        return None;
    }
    o.iter().filter_map(|(_, v)| v.as_object()).find_map(|c| find_object(c, key, depth - 1))
}

/// Parse the `ActiveProcess` section (looked up anywhere in the first few levels of the
/// registry tree, since its parent differs between client versions).
pub fn parse_active_process(registry: &Object) -> Option<ActiveProcess> {
    let ap = find_object(registry, "ActiveProcess", 6)?;
    Some(ActiveProcess { active_user: ap.get_parsed("ActiveUser")?, pid: ap.get_parsed("pid") })
}

/// Read `ActiveProcess` from a `registry.vdf` path.
pub fn active_process(registry_vdf: &Path) -> Result<Option<ActiveProcess>> {
    Ok(read_text_vdf_opt(registry_vdf)?.and_then(|d| parse_active_process(&d)))
}

/// Pick the current user. `active` is the registry's `ActiveProcess` when its pid is known to
/// be alive (pass `None` otherwise).
pub fn pick_current_user(users: &[LoginUser], active: Option<ActiveProcess>) -> Option<&LoginUser> {
    if let Some(ap) = active.filter(|a| a.active_user != 0) {
        if let Some(u) = users.iter().find(|u| u.account_id == ap.active_user) {
            return Some(u);
        }
    }
    users
        .iter()
        .find(|u| u.most_recent)
        .or_else(|| users.iter().filter(|u| u.timestamp.is_some_and(|t| t != 0)).max_by_key(|u| u.timestamp))
}

/// Account ids that have a `userdata/<id>` folder.
pub fn userdata_accounts(root: &SteamRoot) -> Vec<u32> {
    let mut ids: Vec<u32> = std::fs::read_dir(root.userdata_dir())
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| e.file_name().to_string_lossy().parse().ok())
                .filter(|&id: &u32| id != 0)
                .collect()
        })
        .unwrap_or_default();
    ids.sort_unstable();
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vdf::text::parse;

    #[test]
    fn steamid_math() {
        let sid = 76561198000000001u64;
        assert_eq!(STEAMID64_INDIVIDUAL_BASE, 76561197960265728);
        assert_eq!(account_id_from_steamid64(sid), 39734273);
        assert_eq!(steamid64_from_account_id(39734273), sid);
        assert!(is_individual_steamid64(sid));
        assert!(!is_individual_steamid64(12345));
    }

    #[test]
    fn current_user_preference() {
        let doc = parse(
            r#""users" {
                "76561198000000001" { "PersonaName" "A" "MostRecent" "0" "Timestamp" "200" }
                "76561198000000002" { "PersonaName" "B" "mostrecent" "1" "Timestamp" "100" }
                "garbage" { "PersonaName" "C" }
            }"#,
        )
        .unwrap();
        let users = parse_login_users(&doc);
        assert_eq!(users.len(), 2);
        assert_eq!(pick_current_user(&users, None).unwrap().persona_name, "B");
        let ap = ActiveProcess { active_user: 39734273, pid: Some(1) };
        assert_eq!(pick_current_user(&users, Some(ap)).unwrap().persona_name, "A");
        let none = ActiveProcess { active_user: 0, pid: None };
        assert_eq!(pick_current_user(&users, Some(none)).unwrap().persona_name, "B");
        let json = serde_json::to_value(CurrentUser::from(&users[0])).unwrap();
        assert_eq!(json, serde_json::json!({"steamid": "76561198000000001", "persona": "A"}));
    }
}
