// SPDX-License-Identifier: GPL-2.0-or-later
//! Home-app helpers (SPEC §8.3) that read Steam's on-disk data (L0, read-only): Home's own
//! shortcut appid for `hello.homeAppid`, the running game for game-page sections, and the
//! installed games for the game picker. Home hands `steam://open/keyboard` to Steam when a text
//! field starts editing. Nothing here writes anything.

use std::path::Path;
use std::sync::Arc;

use bathys_steam::launch::{Launcher, SystemRunner};
use bathys_steam::shortcuts::{ShortcutsFile, HOME_KEY};

/// Home's shortcut appid: the shortcut carrying `--bathys-shortcut=home` in any account's
/// `shortcuts.vdf`, else the shortcut game id Steam passes in `SteamGameId` (shortcut ids have
/// type 2 in bits 24..31 and the appid in the high 32 bits).
pub fn detect_home_appid(home: &Path) -> Option<u32> {
    if let Some(root) = bathys_steam::paths::discover(home) {
        for account in bathys_steam::users::userdata_accounts(&root) {
            let path = root.shortcuts_vdf(account);
            if let Ok(f) = ShortcutsFile::load(&path) {
                if let Some(s) = f.find_owned(HOME_KEY) {
                    return Some(s.appid);
                }
            }
        }
    }
    std::env::var("SteamGameId").ok().and_then(|s| appid_from_game_id(&s))
}

/// The appid inside a 64-bit shortcut game id (`(appid << 32) | 0x02000000`).
pub fn appid_from_game_id(s: &str) -> Option<u32> {
    let id: u64 = s.trim().parse().ok()?;
    if id >> 24 & 0xff == 2 {
        u32::try_from(id >> 32).ok().filter(|a| *a & 0x8000_0000 != 0)
    } else {
        None
    }
}

/// A game for the picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Game {
    /// App id.
    pub appid: u32,
    /// Name.
    pub name: String,
}

/// The running game (never Home itself), and the installed Steam games sorted by name.
pub fn games(home: &Path, home_appid: Option<u32>) -> (Option<Game>, Vec<Game>) {
    let root = bathys_steam::paths::discover(home);
    let mut installed: Vec<Game> = root
        .as_ref()
        .and_then(|r| bathys_steam::library::installed_apps(r).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|a| a.appid != 228_980) // Steamworks Common Redistributables
        .map(|a| Game { appid: a.appid, name: a.name.clone() })
        .collect();
    installed.sort_by_key(|g| g.name.to_lowercase());
    let current = bathys_steam::running::ProcScanner::system()
        .running_games()
        .into_iter()
        .map(|g| g.appid)
        .find(|a| Some(*a) != home_appid && *a != 0)
        .map(|appid| Game {
            appid,
            name: installed
                .iter()
                .find(|g| g.appid == appid)
                .map(|g| g.name.clone())
                .unwrap_or_else(|| format!("App {appid}")),
        });
    (current, installed)
}

/// Ask Steam to show its on-screen keyboard (L0, `steam://open/keyboard`).
pub fn open_keyboard() {
    let l = Launcher::new(Arc::new(SystemRunner::new()), false);
    if let Err(e) = l.open_url("steam://open/keyboard") {
        tracing::info!("on-screen keyboard: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcut_game_ids() {
        let appid: u32 = 0x8123_4567;
        let gid = (u64::from(appid) << 32) | 0x0200_0000;
        assert_eq!(appid_from_game_id(&gid.to_string()), Some(appid));
        assert_eq!(appid_from_game_id("440"), None, "a Steam app is not a shortcut");
        assert_eq!(appid_from_game_id("junk"), None);
    }

    #[test]
    fn no_steam_means_no_appid() {
        let d = tempfile::tempdir().unwrap();
        // SteamGameId may be set in a developer's shell; only check the file path.
        assert!(bathys_steam::paths::discover(d.path()).is_none());
        let (cur, list) = games(d.path(), None);
        assert!(list.is_empty());
        let _ = cur;
    }
}
