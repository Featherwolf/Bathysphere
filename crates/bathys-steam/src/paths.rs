// SPDX-License-Identifier: GPL-2.0-or-later
//! Finding Steam installations ("roots") and the files inside them.
//!
//! Every function takes the home directory explicitly, so tests can point it at a temp dir.
//! Candidates, in preference order:
//!
//! | Kind | Path |
//! |---|---|
//! | native | `~/.steam/steam` (symlink Steam maintains to the active install) |
//! | native | `~/.steam/root` (older symlink to the same place) |
//! | native | `~/.local/share/Steam` (the default install dir) |
//! | Flatpak | `~/.var/app/com.valvesoftware.Steam/data/Steam` |
//! | Flatpak | `~/.var/app/com.valvesoftware.Steam/.steam/steam` (symlink inside the sandbox home) |
//!
//! Candidates that resolve to the same directory are merged into one [`SteamRoot`] (its
//! `aliases` lists every candidate path that led there). A directory counts as a Steam root if it
//! contains at least one of `steamapps/`, `userdata/`, `config/`, `ubuntu12_32/` or `steam.sh`.

use std::path::{Path, PathBuf};

use serde::Serialize;

/// Flatpak application id of Steam.
pub const FLATPAK_APP_ID: &str = "com.valvesoftware.Steam";

/// How Steam is installed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum InstallKind {
    /// Distribution / SteamOS package (`~/.local/share/Steam`).
    Native,
    /// Flathub package `com.valvesoftware.Steam`.
    Flatpak,
}

/// One Steam installation directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SteamRoot {
    /// Canonical (symlink-resolved) root directory.
    pub path: PathBuf,
    /// Native or Flatpak.
    pub kind: InstallKind,
    /// The candidate paths that resolve here, in preference order.
    pub aliases: Vec<PathBuf>,
}

impl SteamRoot {
    /// A root at a known path (no discovery). The path is canonicalized when possible.
    pub fn at(path: impl Into<PathBuf>, kind: InstallKind) -> Self {
        let path = path.into();
        let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
        Self { path: canon, kind, aliases: vec![path] }
    }

    /// `<root>/steamapps`.
    pub fn steamapps_dir(&self) -> PathBuf {
        self.path.join("steamapps")
    }

    /// `<root>/config`.
    pub fn config_dir(&self) -> PathBuf {
        self.path.join("config")
    }

    /// `<root>/userdata`.
    pub fn userdata_dir(&self) -> PathBuf {
        self.path.join("userdata")
    }

    /// `<root>/userdata/<account_id>/config`.
    pub fn user_config_dir(&self, account_id: u32) -> PathBuf {
        self.userdata_dir().join(account_id.to_string()).join("config")
    }

    /// `<root>/userdata/<account_id>/config/grid` (custom artwork).
    pub fn grid_dir(&self, account_id: u32) -> PathBuf {
        self.user_config_dir(account_id).join("grid")
    }

    /// `<root>/userdata/<account_id>/config/shortcuts.vdf` (non-Steam shortcuts).
    pub fn shortcuts_vdf(&self, account_id: u32) -> PathBuf {
        self.user_config_dir(account_id).join("shortcuts.vdf")
    }

    /// `<root>/userdata/<account_id>/config/localconfig.vdf` (playtime, last played).
    pub fn localconfig_vdf(&self, account_id: u32) -> PathBuf {
        self.user_config_dir(account_id).join("localconfig.vdf")
    }

    /// `<root>/config/loginusers.vdf`.
    pub fn loginusers_vdf(&self) -> PathBuf {
        self.config_dir().join("loginusers.vdf")
    }

    /// `<root>/steamapps/libraryfolders.vdf`, or the pre-2021 `<root>/config/libraryfolders.vdf`
    /// when only that one exists.
    pub fn libraryfolders_vdf(&self) -> PathBuf {
        let modern = self.steamapps_dir().join("libraryfolders.vdf");
        if modern.exists() {
            return modern;
        }
        let legacy = self.config_dir().join("libraryfolders.vdf");
        if legacy.exists() {
            legacy
        } else {
            modern
        }
    }

    /// `<root>/.cef-enable-remote-debugging`, the file that makes Steam open its CEF debug port.
    pub fn debug_flag_file(&self) -> PathBuf {
        self.path.join(crate::cdp::flag::DEBUG_FLAG_FILE)
    }

    /// Steam's `registry.vdf` for this kind of install: `~/.steam/registry.vdf` (native) or
    /// `~/.var/app/com.valvesoftware.Steam/.steam/registry.vdf` (Flatpak).
    pub fn registry_vdf(&self, home: &Path) -> PathBuf {
        match self.kind {
            InstallKind::Native => home.join(".steam").join("registry.vdf"),
            InstallKind::Flatpak => flatpak_home(home).join(".steam").join("registry.vdf"),
        }
    }
}

/// `~/.var/app/com.valvesoftware.Steam`, the Flatpak's private home.
pub fn flatpak_home(home: &Path) -> PathBuf {
    home.join(".var").join("app").join(FLATPAK_APP_ID)
}

/// The candidate root paths in preference order (they may not exist).
pub fn candidates(home: &Path) -> Vec<(PathBuf, InstallKind)> {
    let fp = flatpak_home(home);
    vec![
        (home.join(".steam").join("steam"), InstallKind::Native),
        (home.join(".steam").join("root"), InstallKind::Native),
        (home.join(".local").join("share").join("Steam"), InstallKind::Native),
        (fp.join("data").join("Steam"), InstallKind::Flatpak),
        (fp.join(".steam").join("steam"), InstallKind::Flatpak),
    ]
}

/// True if `dir` looks like a Steam installation.
pub fn looks_like_steam_root(dir: &Path) -> bool {
    dir.is_dir()
        && ["steamapps", "userdata", "config", "ubuntu12_32", "steam.sh"]
            .iter()
            .any(|n| dir.join(n).exists())
}

/// All Steam installations under `home`, deduplicated, native ones first.
pub fn discover_roots(home: &Path) -> Vec<SteamRoot> {
    let mut roots: Vec<SteamRoot> = Vec::new();
    for (cand, kind) in candidates(home) {
        if !looks_like_steam_root(&cand) {
            continue;
        }
        let canon = std::fs::canonicalize(&cand).unwrap_or_else(|_| cand.clone());
        if let Some(existing) = roots.iter_mut().find(|r| r.path == canon) {
            existing.aliases.push(cand);
        } else {
            roots.push(SteamRoot { path: canon, kind, aliases: vec![cand] });
        }
    }
    roots
}

/// The preferred Steam installation: the first native root, else the Flatpak one.
pub fn discover(home: &Path) -> Option<SteamRoot> {
    discover_roots(home).into_iter().next()
}

/// True if Steam's Flatpak is installed for this user (its private home exists), whether or not
/// Steam has created its data directory yet.
pub fn flatpak_installed(home: &Path) -> bool {
    flatpak_home(home).is_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    #[test]
    fn native_symlinks_merge_and_flatpak_found() {
        let home = tempfile::tempdir().unwrap();
        let h = home.path();
        let real = h.join(".local/share/Steam");
        fs::create_dir_all(real.join("steamapps")).unwrap();
        fs::create_dir_all(h.join(".steam")).unwrap();
        symlink(&real, h.join(".steam/steam")).unwrap();
        symlink(&real, h.join(".steam/root")).unwrap();
        let fp = h.join(".var/app/com.valvesoftware.Steam/data/Steam");
        fs::create_dir_all(fp.join("config")).unwrap();

        let roots = discover_roots(h);
        assert_eq!(roots.len(), 2);
        assert_eq!(roots[0].kind, InstallKind::Native);
        assert_eq!(roots[0].path, fs::canonicalize(&real).unwrap());
        assert_eq!(roots[0].aliases.len(), 3);
        assert_eq!(roots[1].kind, InstallKind::Flatpak);
        assert_eq!(discover(h).unwrap().kind, InstallKind::Native);
        assert_eq!(roots[1].registry_vdf(h), h.join(".var/app/com.valvesoftware.Steam/.steam/registry.vdf"));
    }

    #[test]
    fn empty_dirs_are_not_roots() {
        let home = tempfile::tempdir().unwrap();
        fs::create_dir_all(home.path().join(".local/share/Steam")).unwrap();
        assert!(discover(home.path()).is_none());
    }
}
