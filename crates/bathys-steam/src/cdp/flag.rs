// SPDX-License-Identifier: GPL-2.0-or-later
//! Steam's debug-port flag file, `.cef-enable-remote-debugging` in the Steam root.
//!
//! Steam's `steamui.so` checks for this file at start-up and, when present, opens CEF's DevTools
//! port (8080). Decky Loader's installer creates it in `~/.steam/steam/` and, if the Flatpak data
//! directory exists, in `~/.var/app/com.valvesoftware.Steam/data/Steam/`; [`DebugFlag`] uses the
//! same two places (SPEC §4 "Shim").
//!
//! Bathysphere creates the file only when the user turns L2 on (after the notice), records that
//! it did so in `<state_dir>/steam/debug-flag.json`, and when L2 is turned off removes only files
//! it created, and only if Decky Loader is not installed (Decky needs the port too). Changes take
//! effect when Steam restarts.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::fsutil::{read_json, write_json};
use crate::paths::{flatpak_home, InstallKind};

/// File name of the flag.
pub const DEBUG_FLAG_FILE: &str = ".cef-enable-remote-debugging";

/// True if Decky Loader is installed for this user: `~/homebrew/services/PluginLoader` exists
/// (where Decky's installer puts the binary), or its systemd unit exists as
/// `<system_root>/etc/systemd/system/plugin_loader.service` (current installers) or
/// `~/.config/systemd/user/plugin_loader.service` (older ones; the installer still removes it on
/// uninstall). Source: decky-installer `gui/user_install_script.sh` (binary check, unit paths in
/// the uninstall and install steps). Pass `/` as `system_root` outside tests.
pub fn decky_installed(home: &Path, system_root: &Path) -> bool {
    home.join("homebrew/services/PluginLoader").exists()
        || system_root.join("etc/systemd/system/plugin_loader.service").exists()
        || home.join(".config/systemd/user/plugin_loader.service").exists()
}

/// One place the flag can live.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlagLocation {
    /// Native or Flatpak Steam.
    pub kind: InstallKind,
    /// The Steam directory.
    pub dir: PathBuf,
    /// `<dir>/.cef-enable-remote-debugging`.
    pub path: PathBuf,
}

/// State of one location.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlagStatus {
    /// Native or Flatpak.
    pub kind: InstallKind,
    /// Flag path.
    pub path: PathBuf,
    /// The flag file exists.
    pub exists: bool,
    /// Bathysphere created it (per its record).
    pub created_by_us: bool,
}

/// What [`DebugFlag::enable`] / [`DebugFlag::disable`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlagChange {
    /// Files created.
    pub created: Vec<PathBuf>,
    /// Files removed.
    pub removed: Vec<PathBuf>,
    /// Files left in place, with the reason.
    pub kept: Vec<(PathBuf, String)>,
    /// Steam must restart for the change to apply (something was created or removed).
    pub steam_restart_needed: bool,
    /// State after the change.
    pub status: Vec<FlagStatus>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Record {
    created: Vec<PathBuf>,
}

/// Manages the flag file for one home directory.
#[derive(Debug, Clone)]
pub struct DebugFlag {
    home: PathBuf,
    record_path: PathBuf,
}

impl DebugFlag {
    /// Flag manager for `home`, recording what it created in `<state_dir>/steam/debug-flag.json`.
    pub fn new(home: impl Into<PathBuf>, state_dir: &Path) -> Self {
        Self { home: home.into(), record_path: state_dir.join("steam").join("debug-flag.json") }
    }

    /// The record file.
    pub fn record_path(&self) -> &Path {
        &self.record_path
    }

    /// Locations whose Steam directory exists: the native one (`~/.steam/steam`, falling back to
    /// `~/.local/share/Steam`) and the Flatpak one (`~/.var/app/com.valvesoftware.Steam/data/Steam`).
    /// Directories are canonicalized so a symlinked root is handled once.
    pub fn locations(&self) -> Vec<FlagLocation> {
        let native = [self.home.join(".steam/steam"), self.home.join(".local/share/Steam")];
        let flatpak = flatpak_home(&self.home).join("data/Steam");
        let mut out: Vec<FlagLocation> = Vec::new();
        let mut add = |dir: &Path, kind| {
            if let Ok(c) = fs::canonicalize(dir) {
                if c.is_dir() && !out.iter().any(|l| l.dir == c) {
                    out.push(FlagLocation { kind, path: c.join(DEBUG_FLAG_FILE), dir: c });
                }
            }
        };
        if let Some(d) = native.iter().find(|d| d.is_dir()) {
            add(d, InstallKind::Native);
        }
        add(&flatpak, InstallKind::Flatpak);
        out
    }

    fn record(&self) -> Result<Record> {
        read_json(&self.record_path)
    }

    fn status_with(&self, rec: &Record) -> Vec<FlagStatus> {
        self.locations()
            .into_iter()
            .map(|l| FlagStatus {
                kind: l.kind,
                exists: l.path.exists(),
                created_by_us: rec.created.contains(&l.path),
                path: l.path,
            })
            .collect()
    }

    /// Current state of every location.
    pub fn status(&self) -> Result<Vec<FlagStatus>> {
        Ok(self.status_with(&self.record()?))
    }

    /// True if the flag exists in at least one location.
    pub fn is_enabled(&self) -> Result<bool> {
        Ok(self.status()?.iter().any(|s| s.exists))
    }

    /// Create the flag wherever a Steam directory exists and it is missing, and record it.
    /// Existing flags (Decky's, the user's) are left alone and not claimed. Returns
    /// [`Error::SteamNotFound`] (broker code `ENOTSUP`) if there is no Steam directory at all.
    pub fn enable(&self) -> Result<FlagChange> {
        let locations = self.locations();
        if locations.is_empty() {
            return Err(Error::SteamNotFound);
        }
        let mut rec = self.record()?;
        let mut change = FlagChange::default();
        for l in &locations {
            if l.path.exists() {
                if !rec.created.contains(&l.path) {
                    change.kept.push((l.path.clone(), "already present (not created by Bathysphere)".into()));
                }
                continue;
            }
            // Record first so a crash between the two steps cannot leave an unrecorded file.
            if !rec.created.contains(&l.path) {
                rec.created.push(l.path.clone());
                write_json(&self.record_path, &rec)?;
            }
            match OpenOptions::new().write(true).create_new(true).open(&l.path) {
                Ok(f) => {
                    f.sync_all().map_err(|e| Error::io("fsync", &l.path, e))?;
                    change.created.push(l.path.clone());
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    // Raced with someone else: it is theirs.
                    rec.created.retain(|p| p != &l.path);
                    write_json(&self.record_path, &rec)?;
                    change.kept.push((l.path.clone(), "created concurrently by someone else".into()));
                }
                Err(e) => {
                    rec.created.retain(|p| p != &l.path);
                    write_json(&self.record_path, &rec)?;
                    return Err(Error::io("create", &l.path, e));
                }
            }
        }
        change.steam_restart_needed = !change.created.is_empty();
        change.status = self.status_with(&rec);
        Ok(change)
    }

    /// Remove flags Bathysphere created, unless `decky_present` (see [`decky_installed`]).
    /// Flags created by others are never removed.
    pub fn disable(&self, decky_present: bool) -> Result<FlagChange> {
        let mut rec = self.record()?;
        let mut change = FlagChange::default();
        for l in self.locations() {
            let ours = rec.created.contains(&l.path);
            if !l.path.exists() {
                continue;
            }
            if !ours {
                change.kept.push((l.path.clone(), "not created by Bathysphere".into()));
            } else if decky_present {
                change.kept.push((l.path.clone(), "Decky Loader is installed and needs the debug port".into()));
            } else {
                fs::remove_file(&l.path).map_err(|e| Error::io("remove", &l.path, e))?;
                rec.created.retain(|p| p != &l.path);
                change.removed.push(l.path.clone());
            }
        }
        // Forget records of files that no longer exist (removed by the user or another tool).
        rec.created.retain(|p| p.exists());
        write_json(&self.record_path, &rec)?;
        change.steam_restart_needed = !change.removed.is_empty();
        change.status = self.status_with(&rec);
        Ok(change)
    }
}
