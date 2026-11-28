// SPDX-License-Identifier: GPL-2.0-or-later
//! Custom library artwork in `<root>/userdata/<accountid>/config/grid/`.
//!
//! # File names
//!
//! `<appid><suffix>.<png|jpg>`, with the suffix per kind taken from Steam's own UI code
//! (`GetCustomImageSuffix` in `steamui/ui.js`, SteamTracking commit 76b2fdb5, Nov 2026), which maps
//! `ELibraryAssetType` 0 Capsule → `p`, 1 Hero → `_hero`, 2 Logo → `_logo`, 3 Header → `` (empty);
//! the same code (`GetCustomImageURLs`) looks for `.jpg` before `.png`:
//!
//! | kind | Steam asset | file |
//! |---|---|---|
//! | `grid` | portrait capsule (600×900) | `<appid>p.png` |
//! | `wide` | header / landscape capsule (920×430) | `<appid>.png` |
//! | `hero` | library hero | `<appid>_hero.png` |
//! | `logo` | library logo | `<appid>_logo.png` |
//! | `icon` | icon | `<appid>_icon.png` |
//!
//! `icon` (asset type 4) has no suffix in Steam's UI code; `_icon` is the convention of
//! SteamGridDB and Steam-ROM-Manager and is not confirmed by a Steam source.
//!
//! # Ownership and restore
//!
//! [`ArtworkStore`] keeps a ledger (JSON, in Bathysphere's state directory) of every file it
//! wrote, with its SHA-256. Before writing, any existing file for the same app and kind (either
//! extension) that is not ours is moved into the store's backup directory and recorded. Reset
//! removes our file only if its content is still exactly what we wrote, then moves the backups
//! back. Files we did not write are never deleted: if the user replaces our file and we set
//! artwork again, their new file is backed up too and the older backup is kept; reset restores
//! the newest one and leaves the older ones in the backup directory (reported in
//! [`ResetOutcome::kept_backups`]). Symlinks the user put in the grid folder (even dangling ones)
//! are moved aside and back as links. The ledger is updated before the files are touched, so an
//! interrupted operation leaves enough information to finish the reset.
//!
//! The store is not safe for concurrent use by several processes; within one process the
//! [`crate::Steam`] facade serializes calls.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::fsutil::{atomic_write_nofollow, entry_exists, move_file, read_json, unique_suffix, unix_now, write_json};

/// Largest image accepted (SPEC §3.3: ≤ 10 MB).
pub const MAX_ARTWORK_BYTES: usize = 10 * 1024 * 1024;

/// The artwork kinds of `steam.artwork.set` (SPEC §5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtworkKind {
    /// Portrait library capsule.
    Grid,
    /// Landscape header capsule.
    Wide,
    /// Library hero banner.
    Hero,
    /// Library logo.
    Logo,
    /// Icon.
    Icon,
}

impl ArtworkKind {
    /// All kinds.
    pub const ALL: [ArtworkKind; 5] =
        [ArtworkKind::Grid, ArtworkKind::Wide, ArtworkKind::Hero, ArtworkKind::Logo, ArtworkKind::Icon];

    /// File-name suffix after the app id.
    pub fn suffix(self) -> &'static str {
        match self {
            ArtworkKind::Grid => "p",
            ArtworkKind::Wide => "",
            ArtworkKind::Hero => "_hero",
            ArtworkKind::Logo => "_logo",
            ArtworkKind::Icon => "_icon",
        }
    }

    /// The wire name (`grid`, `wide`, `hero`, `logo`, `icon`).
    pub fn as_str(self) -> &'static str {
        match self {
            ArtworkKind::Grid => "grid",
            ArtworkKind::Wide => "wide",
            ArtworkKind::Hero => "hero",
            ArtworkKind::Logo => "logo",
            ArtworkKind::Icon => "icon",
        }
    }

    /// Parse a wire name.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// Image formats Steam reads from the grid folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    /// PNG (`89 50 4E 47 0D 0A 1A 0A`).
    Png,
    /// JPEG (`FF D8 FF`).
    Jpeg,
}

impl ImageFormat {
    /// File extension Steam looks for (`png` / `jpg`).
    pub fn extension(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
        }
    }
}

/// Check size and magic bytes; returns the format.
pub fn validate_image(data: &[u8]) -> Result<ImageFormat> {
    if data.is_empty() {
        return Err(Error::InvalidArgument("artwork is empty".into()));
    }
    if data.len() > MAX_ARTWORK_BYTES {
        return Err(Error::InvalidArgument(format!(
            "artwork is {} bytes; the limit is {MAX_ARTWORK_BYTES}",
            data.len()
        )));
    }
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Ok(ImageFormat::Png)
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Ok(ImageFormat::Jpeg)
    } else {
        Err(Error::InvalidArgument("artwork must be a PNG or JPEG image".into()))
    }
}

/// `<appid><suffix>.<ext>`.
pub fn file_name(appid: u32, kind: ArtworkKind, format: ImageFormat) -> String {
    format!("{appid}{}.{}", kind.suffix(), format.extension())
}

fn candidate_names(appid: u32, kind: ArtworkKind) -> [String; 2] {
    [file_name(appid, kind, ImageFormat::Png), file_name(appid, kind, ImageFormat::Jpeg)]
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Hash of a file we may have written. Anything that is not a regular file of at most
/// [`MAX_ARTWORK_BYTES`] cannot be ours and is not read (a user's symlink to a device or a huge
/// file must not make us read without bound).
fn sha256_file(path: &Path) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_ARTWORK_BYTES as u64 {
        return None;
    }
    crate::fsutil::read_bounded(path, MAX_ARTWORK_BYTES as u64).ok().map(|d| sha256_hex(&d))
}

fn check_appid(appid: u32) -> Result<()> {
    if appid == 0 {
        return Err(Error::InvalidArgument("appid 0 is not an app".into()));
    }
    Ok(())
}

/// A user file we moved aside.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Displaced {
    /// Original file name in the grid folder.
    pub file: String,
    /// Where it is now.
    pub backup: PathBuf,
}

/// One file Bathysphere wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LedgerEntry {
    /// Canonical grid folder.
    pub grid_dir: PathBuf,
    /// App id.
    pub appid: u32,
    /// Kind.
    pub kind: ArtworkKind,
    /// File name we wrote.
    pub file: String,
    /// SHA-256 of what we wrote (hex).
    pub sha256: String,
    /// Unix seconds.
    pub written_at: u64,
    /// User files moved aside to make room, to restore on reset.
    pub displaced: Vec<Displaced>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Ledger {
    version: u32,
    entries: Vec<LedgerEntry>,
}

/// Result of [`ArtworkStore::set`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SetOutcome {
    /// The file written.
    pub path: PathBuf,
    /// Detected format.
    pub format: ImageFormat,
    /// User files moved into the backup directory by this call.
    pub backed_up: Vec<PathBuf>,
}

/// Result of [`ArtworkStore::reset`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetOutcome {
    /// We had written artwork for this app and kind.
    pub had_entry: bool,
    /// Our file was removed.
    pub removed: Option<PathBuf>,
    /// Our file had been changed by someone else and was left in place.
    pub left_modified: Option<PathBuf>,
    /// Backups moved back into the grid folder.
    pub restored: Vec<PathBuf>,
    /// Backups that were not restored because a file of that name exists again (including an
    /// older backup of a name whose newer backup was just restored); they stay in the backup
    /// directory.
    pub kept_backups: Vec<PathBuf>,
}

/// Writes and resets custom artwork with a ledger of what it wrote.
#[derive(Debug, Clone)]
pub struct ArtworkStore {
    ledger_path: PathBuf,
    backup_dir: PathBuf,
}

impl ArtworkStore {
    /// A store whose ledger is `<state_dir>/steam/artwork-ledger.json` and whose backups go to
    /// `<state_dir>/steam/artwork-backups/`.
    pub fn new(state_dir: &Path) -> Self {
        let base = state_dir.join("steam");
        Self { ledger_path: base.join("artwork-ledger.json"), backup_dir: base.join("artwork-backups") }
    }

    /// The ledger file.
    pub fn ledger_path(&self) -> &Path {
        &self.ledger_path
    }

    /// The backup directory.
    pub fn backup_dir(&self) -> &Path {
        &self.backup_dir
    }

    fn load(&self) -> Result<Ledger> {
        read_json(&self.ledger_path)
    }

    fn save(&self, ledger: &Ledger) -> Result<()> {
        let mut l = ledger.clone();
        l.version = 1;
        write_json(&self.ledger_path, &l)
    }

    /// Every file currently recorded as ours.
    pub fn entries(&self) -> Result<Vec<LedgerEntry>> {
        Ok(self.load()?.entries)
    }

    fn canonical_grid(grid_dir: &Path) -> Result<PathBuf> {
        fs::create_dir_all(grid_dir).map_err(|e| Error::io("create dir", grid_dir, e))?;
        fs::canonicalize(grid_dir).map_err(|e| Error::io("resolve", grid_dir, e))
    }

    /// Set artwork for `appid`/`kind` in `grid_dir` (created if missing).
    pub fn set(&self, grid_dir: &Path, appid: u32, kind: ArtworkKind, data: &[u8]) -> Result<SetOutcome> {
        check_appid(appid)?;
        let format = validate_image(data)?;
        let grid = Self::canonical_grid(grid_dir)?;
        let target_name = file_name(appid, kind, format);
        let mut ledger = self.load()?;
        let idx = ledger.entries.iter().position(|e| e.grid_dir == grid && e.appid == appid && e.kind == kind);
        let mut entry = match idx {
            Some(i) => ledger.entries.remove(i),
            None => LedgerEntry {
                grid_dir: grid.clone(),
                appid,
                kind,
                file: target_name.clone(),
                sha256: String::new(),
                written_at: 0,
                displaced: Vec::new(),
            },
        };

        // Plan: which existing files are ours (replace/remove) and which belong to the user
        // (move aside).
        let mut ours_to_remove: Vec<PathBuf> = Vec::new();
        let mut to_displace: Vec<(String, PathBuf, PathBuf)> = Vec::new();
        let sub = self.backup_dir.join(&sha256_hex(grid.as_os_str().as_encoded_bytes())[..16]);
        for name in candidate_names(appid, kind) {
            let path = grid.join(&name);
            if !entry_exists(&path) {
                continue;
            }
            let is_ours = !entry.sha256.is_empty()
                && name == entry.file
                && sha256_file(&path).as_deref() == Some(entry.sha256.as_str());
            if is_ours {
                if name != target_name {
                    ours_to_remove.push(path);
                }
            } else {
                let backup = sub.join(format!("{}-{name}", unique_suffix()));
                to_displace.push((name, path, backup));
            }
        }

        // Record intent first. Older backups of the same name are kept (newest last).
        for (name, _, backup) in &to_displace {
            entry.displaced.push(Displaced { file: name.clone(), backup: backup.clone() });
        }
        entry.file = target_name.clone();
        entry.sha256 = sha256_hex(data);
        entry.written_at = unix_now();
        ledger.entries.push(entry);
        self.save(&ledger)?;

        let mut backed_up = Vec::new();
        for (_, from, to) in &to_displace {
            move_file(from, to)?;
            backed_up.push(to.clone());
        }
        for p in ours_to_remove {
            fs::remove_file(&p).map_err(|e| Error::io("remove", &p, e))?;
        }
        let path = grid.join(&target_name);
        // Our own file: a symlink planted at its name is replaced, never followed.
        atomic_write_nofollow(&path, data)?;
        Ok(SetOutcome { path, format, backed_up })
    }

    /// Undo our artwork for `appid`/`kind`: remove our file if unchanged and restore the user's
    /// previous files (the newest backup of each name; older ones stay in the backup directory).
    /// If we never wrote artwork for it, nothing is touched.
    pub fn reset(&self, grid_dir: &Path, appid: u32, kind: ArtworkKind) -> Result<ResetOutcome> {
        check_appid(appid)?;
        let mut out = ResetOutcome::default();
        let Ok(grid) = fs::canonicalize(grid_dir) else {
            // No grid folder: we cannot have written anything there that still exists; drop any
            // stale ledger entry so the ledger does not grow forever.
            let mut ledger = self.load()?;
            let before = ledger.entries.len();
            ledger.entries.retain(|e| !(e.grid_dir == grid_dir && e.appid == appid && e.kind == kind));
            if ledger.entries.len() != before {
                out.had_entry = true;
                self.save(&ledger)?;
            }
            return Ok(out);
        };
        let mut ledger = self.load()?;
        let Some(idx) = ledger.entries.iter().position(|e| e.grid_dir == grid && e.appid == appid && e.kind == kind)
        else {
            return Ok(out);
        };
        out.had_entry = true;
        let entry = ledger.entries[idx].clone();

        let ours = grid.join(&entry.file);
        if entry_exists(&ours) {
            if sha256_file(&ours).as_deref() == Some(entry.sha256.as_str()) {
                fs::remove_file(&ours).map_err(|e| Error::io("remove", &ours, e))?;
                out.removed = Some(ours);
            } else {
                out.left_modified = Some(ours);
            }
        }
        // Newest first, so the user's most recent file of each name is the one put back.
        for d in entry.displaced.iter().rev() {
            let dest = grid.join(&d.file);
            if !entry_exists(&d.backup) {
                continue;
            }
            if entry_exists(&dest) {
                out.kept_backups.push(d.backup.clone());
            } else {
                move_file(&d.backup, &dest)?;
                out.restored.push(dest);
            }
        }
        ledger.entries.remove(idx);
        self.save(&ledger)?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_validation() {
        assert_eq!(file_name(440, ArtworkKind::Grid, ImageFormat::Png), "440p.png");
        assert_eq!(file_name(440, ArtworkKind::Wide, ImageFormat::Jpeg), "440.jpg");
        assert_eq!(file_name(440, ArtworkKind::Hero, ImageFormat::Png), "440_hero.png");
        assert_eq!(file_name(440, ArtworkKind::Logo, ImageFormat::Png), "440_logo.png");
        assert_eq!(file_name(440, ArtworkKind::Icon, ImageFormat::Png), "440_icon.png");
        assert_eq!(ArtworkKind::parse("hero"), Some(ArtworkKind::Hero));
        assert_eq!(ArtworkKind::parse("banner"), None);
        assert!(validate_image(b"").is_err());
        assert!(validate_image(b"GIF89a").is_err());
        assert_eq!(validate_image(b"\xFF\xD8\xFF\xE0").unwrap(), ImageFormat::Jpeg);
        let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
        big.resize(MAX_ARTWORK_BYTES + 1, 0);
        assert!(validate_image(&big).is_err());
        big.truncate(MAX_ARTWORK_BYTES);
        assert_eq!(validate_image(&big).unwrap(), ImageFormat::Png);
    }
}
