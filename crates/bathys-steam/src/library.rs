// SPDX-License-Identifier: GPL-2.0-or-later
//! Installed apps from Steam's own files (read-only):
//!
//! - `<root>/steamapps/libraryfolders.vdf` lists the library folders (both the current format,
//!   `"libraryfolders" { "0" { "path" "..." "apps" {..} } }`, and the pre-2021 one,
//!   `"LibraryFolders" { "1" "/path" }`, are accepted);
//! - `<library>/steamapps/appmanifest_<appid>.acf` describes each installed app;
//! - `<root>/userdata/<accountid>/config/localconfig.vdf` holds per-user playtime and last-played
//!   times under `UserLocalConfigStore/Software/Valve/Steam/apps/<appid>/{Playtime,LastPlayed}`
//!   (the same key names appear as `Software\Valve\Steam\Apps\%d\Playtime` / `\LastPlayed` in
//!   Steam's `steamclient.so`).
//!
//! [`AppSummary`] and [`AppDetails`] serialize to the result shapes of `steam.apps.list` and
//! `steam.apps.details` (SPEC §5.3).
//!
//! Paths from these files are not trusted blindly: library paths that are not absolute are
//! ignored, and an `installdir` that is empty, absolute or contains `..` yields no install path
//! (rather than one outside `steamapps/common`). Manifests larger than [`MAX_MANIFEST_BYTES`] are
//! skipped.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{Error, Result};
use crate::fsutil::{read_text_vdf_max, read_text_vdf_opt};
use crate::paths::SteamRoot;
use crate::vdf::text::{Object, Value};

/// Bits of an app manifest's `StateFlags` (Steamworks SDK `EAppState`).
pub mod state_flags {
    /// `k_EAppStateUninstalled`.
    pub const UNINSTALLED: u32 = 0x1;
    /// `k_EAppStateUpdateRequired`.
    pub const UPDATE_REQUIRED: u32 = 0x2;
    /// `k_EAppStateFullyInstalled`.
    pub const FULLY_INSTALLED: u32 = 0x4;
    /// `k_EAppStateEncrypted`.
    pub const ENCRYPTED: u32 = 0x8;
    /// `k_EAppStateLocked`.
    pub const LOCKED: u32 = 0x10;
    /// `k_EAppStateFilesMissing`.
    pub const FILES_MISSING: u32 = 0x20;
    /// `k_EAppStateAppRunning`.
    pub const APP_RUNNING: u32 = 0x40;
    /// `k_EAppStateFilesCorrupt`.
    pub const FILES_CORRUPT: u32 = 0x80;
    /// `k_EAppStateUpdateRunning`.
    pub const UPDATE_RUNNING: u32 = 0x100;
    /// `k_EAppStateUpdatePaused`.
    pub const UPDATE_PAUSED: u32 = 0x200;
    /// `k_EAppStateUpdateStarted`.
    pub const UPDATE_STARTED: u32 = 0x400;
    /// `k_EAppStateUninstalling`.
    pub const UNINSTALLING: u32 = 0x800;
    /// `k_EAppStateBackupRunning`.
    pub const BACKUP_RUNNING: u32 = 0x1000;
    /// `k_EAppStateReconfiguring`.
    pub const RECONFIGURING: u32 = 0x10000;
    /// `k_EAppStateValidating`.
    pub const VALIDATING: u32 = 0x20000;
    /// `k_EAppStateAddingFiles`.
    pub const ADDING_FILES: u32 = 0x40000;
    /// `k_EAppStatePreallocating`.
    pub const PREALLOCATING: u32 = 0x80000;
    /// `k_EAppStateDownloading`.
    pub const DOWNLOADING: u32 = 0x100000;
    /// `k_EAppStateStaging`.
    pub const STAGING: u32 = 0x200000;
    /// `k_EAppStateCommitting`.
    pub const COMMITTING: u32 = 0x400000;
    /// `k_EAppStateUpdateStopping`.
    pub const UPDATE_STOPPING: u32 = 0x800000;
}

/// Largest `appmanifest_*.acf` read. Real manifests are a few KB (depots, user config).
pub const MAX_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;

/// One Steam library folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryFolder {
    /// The folder (the one that contains `steamapps/`).
    pub path: PathBuf,
    /// User label, often empty.
    pub label: String,
    /// False if the folder is listed but not present (e.g. an SD card that is not inserted).
    pub available: bool,
    /// App ids `libraryfolders.vdf` says live here (may be empty for the legacy format).
    pub app_ids: Vec<u32>,
}

/// An app with an `appmanifest_<appid>.acf`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledApp {
    /// Steam app id.
    pub appid: u32,
    /// Display name from the manifest.
    pub name: String,
    /// The `installdir` folder name (relative to `steamapps/common`), as written in the manifest.
    pub install_dir_name: String,
    /// Absolute install path `<library>/steamapps/common/<installdir>`; `None` when `installdir`
    /// is empty, absolute or contains `..` (it would point outside `steamapps/common`).
    pub install_path: Option<PathBuf>,
    /// The library folder holding the app.
    pub library_path: PathBuf,
    /// `SizeOnDisk` in bytes.
    pub size_on_disk: Option<u64>,
    /// `buildid`.
    pub build_id: Option<u64>,
    /// `LastUpdated`, Unix seconds.
    pub last_updated: Option<u64>,
    /// `LastPlayed` from the manifest (newer clients write it), Unix seconds.
    pub last_played: Option<u64>,
    /// Raw `StateFlags` (see [`state_flags`]).
    pub state_flags: u32,
    /// The manifest file.
    pub manifest_path: PathBuf,
}

impl InstalledApp {
    /// True if `StateFlags` has `FullyInstalled`.
    pub fn is_fully_installed(&self) -> bool {
        self.state_flags & state_flags::FULLY_INSTALLED != 0
    }

    /// True if an update is required, running, paused or downloading.
    pub fn is_updating(&self) -> bool {
        self.state_flags
            & (state_flags::UPDATE_REQUIRED
                | state_flags::UPDATE_RUNNING
                | state_flags::UPDATE_PAUSED
                | state_flags::UPDATE_STARTED
                | state_flags::DOWNLOADING
                | state_flags::STAGING
                | state_flags::COMMITTING)
            != 0
    }
}

/// Per-user play statistics from `localconfig.vdf`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlayStats {
    /// Total playtime in minutes (`Playtime`).
    pub playtime_minutes: Option<u64>,
    /// Last played, Unix seconds (`LastPlayed`, 0 treated as never).
    pub last_played: Option<u64>,
}

/// One element of the `steam.apps.list` result (SPEC §5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSummary {
    /// App id (for non-Steam shortcuts: the 32-bit shortcut app id).
    pub appid: u32,
    /// Display name.
    pub name: String,
    /// Fully installed.
    pub installed: bool,
    /// Bytes on disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_on_disk: Option<u64>,
    /// Unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_played: Option<u64>,
    /// Minutes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playtime_minutes: Option<u64>,
}

/// The `steam.apps.details` result (SPEC §5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppDetails {
    /// App id.
    pub appid: u32,
    /// Display name.
    pub name: String,
    /// Fully installed.
    pub installed: bool,
    /// Absolute install directory.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub install_dir: Option<String>,
    /// Bytes on disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_on_disk: Option<u64>,
    /// Steam build id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_id: Option<u64>,
    /// Unix seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<u64>,
}

impl From<&InstalledApp> for AppDetails {
    fn from(a: &InstalledApp) -> Self {
        AppDetails {
            appid: a.appid,
            name: a.name.clone(),
            installed: a.is_fully_installed(),
            install_dir: a.install_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            size_on_disk: a.size_on_disk,
            build_id: a.build_id,
            last_updated: a.last_updated,
        }
    }
}

fn canon(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_owned())
}

fn nonzero(v: Option<u64>) -> Option<u64> {
    v.filter(|&x| x != 0)
}

/// Extract library folders from a parsed `libraryfolders.vdf` (either format). Returns
/// `(path, label, app ids)` in file order.
pub fn parse_library_folders(doc: &Object) -> Vec<(PathBuf, String, Vec<u32>)> {
    let Some(top) = doc.get_object("libraryfolders") else { return Vec::new() };
    let mut out = Vec::new();
    for (key, value) in top.iter() {
        if key.parse::<u32>().is_err() {
            continue;
        }
        match value {
            Value::String(path) if !path.is_empty() => out.push((PathBuf::from(path), String::new(), Vec::new())),
            Value::Object(o) => {
                let Some(path) = o.get_str("path").filter(|p| !p.is_empty()) else { continue };
                let label = o.get_str("label").unwrap_or_default().to_owned();
                let apps = o
                    .get_object("apps")
                    .map(|a| a.iter().filter_map(|(k, _)| k.parse().ok()).collect())
                    .unwrap_or_default();
                out.push((PathBuf::from(path), label, apps));
            }
            _ => {}
        }
    }
    out
}

/// The library folders of a root. The root itself is always included (first), even when
/// `libraryfolders.vdf` is missing or does not list it.
pub fn library_folders(root: &SteamRoot) -> Result<Vec<LibraryFolder>> {
    let mut folders = vec![LibraryFolder {
        path: root.path.clone(),
        label: String::new(),
        available: root.steamapps_dir().is_dir(),
        app_ids: Vec::new(),
    }];
    if let Some(doc) = read_text_vdf_opt(&root.libraryfolders_vdf())? {
        for (path, label, app_ids) in parse_library_folders(&doc) {
            let c = canon(&path);
            if let Some(existing) = folders.iter_mut().find(|f| canon(&f.path) == c) {
                if existing.label.is_empty() {
                    existing.label = label;
                }
                if existing.app_ids.is_empty() {
                    existing.app_ids = app_ids;
                }
                continue;
            }
            if !path.is_absolute() {
                // Steam writes absolute paths; a relative one would resolve against our cwd.
                tracing::warn!(path = %path.display(), "ignoring relative library folder path");
                continue;
            }
            let available = path.join("steamapps").is_dir();
            folders.push(LibraryFolder { path, label, available, app_ids });
        }
    }
    Ok(folders)
}

/// Build an [`InstalledApp`] from a parsed manifest. `None` if it has no valid `appid`.
pub fn parse_app_manifest(doc: &Object, library_path: &Path, manifest_path: &Path) -> Option<InstalledApp> {
    let st = doc.get_object("AppState")?;
    let appid: u32 = st.get_parsed("appid")?;
    let install_dir_name = st.get_str("installdir").unwrap_or_default().to_owned();
    let rel = Path::new(&install_dir_name);
    let safe = !install_dir_name.is_empty()
        && rel.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir))
        && rel.components().any(|c| matches!(c, std::path::Component::Normal(_)));
    let install_path = safe.then(|| library_path.join("steamapps").join("common").join(rel));
    Some(InstalledApp {
        appid,
        name: st.get_str("name").unwrap_or_default().to_owned(),
        install_dir_name,
        install_path,
        library_path: library_path.to_owned(),
        size_on_disk: st.get_parsed("SizeOnDisk"),
        build_id: st.get_parsed("buildid"),
        last_updated: nonzero(st.get_parsed("LastUpdated")),
        last_played: nonzero(st.get_parsed("LastPlayed")),
        state_flags: st.get_parsed("StateFlags").unwrap_or(0),
        manifest_path: manifest_path.to_owned(),
    })
}

/// Scan one library folder's `steamapps/appmanifest_*.acf`. Unreadable or malformed manifests
/// are skipped (logged at warn level) so one bad file does not hide the rest.
pub fn scan_library(library_path: &Path) -> Result<Vec<InstalledApp>> {
    let dir = library_path.join("steamapps");
    let rd = match std::fs::read_dir(&dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io("list", &dir, e)),
    };
    let mut apps = Vec::new();
    for ent in rd.flatten() {
        let name = ent.file_name();
        let name = name.to_string_lossy();
        let Some(id) = name.strip_prefix("appmanifest_").and_then(|r| r.strip_suffix(".acf")) else { continue };
        if id.parse::<u32>().is_err() {
            continue;
        }
        let path = ent.path();
        match read_text_vdf_max(&path, MAX_MANIFEST_BYTES) {
            Ok(doc) => match parse_app_manifest(&doc, library_path, &path) {
                Some(app) => apps.push(app),
                None => tracing::warn!(path = %path.display(), "app manifest without a valid appid"),
            },
            Err(e) => tracing::warn!(path = %path.display(), error = %e, "skipping unreadable app manifest"),
        }
    }
    Ok(apps)
}

/// All apps with a manifest in any available library folder of `root`, sorted by name (case
/// insensitive) then appid. An app found in several libraries is reported once: the fully
/// installed copy wins, then the most recently updated.
pub fn installed_apps(root: &SteamRoot) -> Result<Vec<InstalledApp>> {
    let mut by_id: HashMap<u32, InstalledApp> = HashMap::new();
    for folder in library_folders(root)?.into_iter().filter(|f| f.available) {
        for app in scan_library(&folder.path)? {
            match by_id.get(&app.appid) {
                Some(cur)
                    if (cur.is_fully_installed(), cur.last_updated)
                        >= (app.is_fully_installed(), app.last_updated) => {}
                _ => {
                    by_id.insert(app.appid, app);
                }
            }
        }
    }
    let mut apps: Vec<_> = by_id.into_values().collect();
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.appid.cmp(&b.appid)));
    Ok(apps)
}

/// Extract per-app play stats from a parsed `localconfig.vdf`.
pub fn parse_play_stats(doc: &Object) -> HashMap<u32, PlayStats> {
    let mut out = HashMap::new();
    let Some(apps) = doc.path_object(&["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"]) else {
        return out;
    };
    for (key, value) in apps.iter() {
        let (Ok(appid), Some(o)) = (key.parse::<u32>(), value.as_object()) else { continue };
        let stats = PlayStats {
            playtime_minutes: o.get_parsed("Playtime"),
            last_played: nonzero(o.get_parsed("LastPlayed")),
        };
        if stats.playtime_minutes.is_some() || stats.last_played.is_some() {
            out.insert(appid, stats);
        }
    }
    out
}

/// Read play stats for one account. A missing `localconfig.vdf` yields an empty map.
pub fn play_stats(root: &SteamRoot, account_id: u32) -> Result<HashMap<u32, PlayStats>> {
    Ok(read_text_vdf_opt(&root.localconfig_vdf(account_id))?
        .map(|d| parse_play_stats(&d))
        .unwrap_or_default())
}

/// Combine installed apps with play stats into `steam.apps.list` entries. With
/// `installed_only`, apps whose manifest is not fully installed (downloading, update
/// required, ...) are left out.
pub fn summaries(apps: &[InstalledApp], stats: &HashMap<u32, PlayStats>, installed_only: bool) -> Vec<AppSummary> {
    apps.iter()
        .filter(|a| !installed_only || a.is_fully_installed())
        .map(|a| {
            let s = stats.get(&a.appid).copied().unwrap_or_default();
            AppSummary {
                appid: a.appid,
                name: a.name.clone(),
                installed: a.is_fully_installed(),
                size_on_disk: a.size_on_disk,
                last_played: s.last_played.or(a.last_played),
                playtime_minutes: s.playtime_minutes,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vdf::text::parse;

    #[test]
    fn legacy_library_format() {
        let doc = parse(
            "\"LibraryFolders\"\n{\n\t\"TimeNextStatsReport\"\t\t\"1\"\n\t\"ContentStatsID\"\t\t\"-1\"\n\t\"1\"\t\t\"/mnt/games\"\n}\n",
        )
        .unwrap();
        let f = parse_library_folders(&doc);
        assert_eq!(f, vec![(PathBuf::from("/mnt/games"), String::new(), vec![])]);
    }

    #[test]
    fn manifest_fields() {
        let doc = parse(
            "\"AppState\"{\"appid\" \"10\" \"name\" \"X\" \"StateFlags\" \"1026\" \"installdir\" \"x\" \"LastUpdated\" \"0\" \"SizeOnDisk\" \"5\" \"buildid\" \"7\"}",
        )
        .unwrap();
        let a = parse_app_manifest(&doc, Path::new("/lib"), Path::new("/lib/steamapps/appmanifest_10.acf")).unwrap();
        assert_eq!(a.appid, 10);
        assert!(!a.is_fully_installed());
        assert!(a.is_updating());
        assert_eq!(a.last_updated, None);
        assert_eq!(a.install_path, Some(PathBuf::from("/lib/steamapps/common/x")));
        assert_eq!(a.build_id, Some(7));
    }
}
