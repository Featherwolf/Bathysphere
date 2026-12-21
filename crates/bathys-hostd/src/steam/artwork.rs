// SPDX-License-Identifier: GPL-2.0-or-later
//! `steam.artwork.set` / `steam.artwork.reset` (§3.3, §5.3).
//!
//! The source is `asset:<package path>` or a path under the plugin's `files/` (needs
//! `files.plugin`), a PNG or JPEG of at most 10 MiB, read through the confined `openat2` helper.
//! The media worker decodes and re-encodes it to PNG ([`crate::broker::Media::reencode`]) before
//! anything is written. The file goes into the current user's grid folder as a temp file
//! created with `openat2` (`RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS`, `O_EXCL`) and renamed into
//! place. File names follow Steam's (bathys-steam [`bathys_steam::artwork::file_name`]); Steam
//! prefers `.jpg` over `.png`, so a JPEG of the same kind is moved aside too.
//!
//! Before the plugin's first `set` for an (account, appid, kind), whatever was there is copied
//! to `data/plugin-data/<id>/artwork-backup/` and recorded in its `ledger.json` (written before
//! any file in the grid folder changes). `reset` removes the PNG the plugin wrote (only if it is
//! still exactly what it wrote) and restores the backups, or leaves nothing when there was
//! nothing. A link or other non-regular file in the grid folder where the artwork goes is never
//! replaced (`EPERM`).

use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustix::fs::{AtFlags, Mode, OFlags, ResolveFlags};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use bathys_proto::rpc::broker::{limits, ArtworkKind, ArtworkResetParams, ArtworkSetParams, ArtworkSource};
use bathys_steam::artwork::{file_name, ArtworkKind as SteamKind, ImageFormat};
use bathys_steam::Steam;

use crate::broker::{ImageWant, Media};
use crate::steam::files;
use crate::types::{internal, rpc_err, ErrorCode, Permission, PluginCtx, RpcResult, RpcResultExt};
use bathys_proto::paths::Paths;

/// A user's existing artwork file larger than this is not backed up (and not replaced).
const MAX_BACKUP_BYTES: u64 = 64 * 1024 * 1024;

fn steam_kind(k: ArtworkKind) -> SteamKind {
    match k {
        ArtworkKind::Grid => SteamKind::Grid,
        ArtworkKind::Hero => SteamKind::Hero,
        ArtworkKind::Logo => SteamKind::Logo,
        ArtworkKind::Icon => SteamKind::Icon,
        ArtworkKind::Wide => SteamKind::Wide,
    }
}

/// One saved file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Backup {
    /// File name in the grid folder.
    name: String,
    /// File name in the backup folder.
    file: String,
}

/// What the plugin did for one (account, appid, kind).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Entry {
    account: u32,
    appid: u32,
    kind: ArtworkKind,
    /// SHA-256 (hex) of the PNG last written.
    written: String,
    /// Its size.
    #[serde(default)]
    bytes: u64,
    /// The user's files saved before the first write.
    backups: Vec<Backup>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u32,
    entries: Vec<Entry>,
}

/// The most a plugin's artwork may take in the grid folder: it stays there when the plugin goes.
const MAX_PLUGIN_BYTES: u64 = 2 << 30;

/// The per-plugin backup folder.
pub fn backup_dir(paths: &Paths, plugin: &PluginCtx) -> PathBuf {
    paths.plugin_data_dir(&plugin.id).join("artwork-backup")
}

fn load(dir: &Path) -> RpcResult<Ledger> {
    match crate::util::fs::read_limited(&dir.join("ledger.json"), 4 * 1024 * 1024) {
        Ok(b) => serde_json::from_slice(&b).map_err(|_| internal("the artwork backup ledger is corrupt")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Ledger { version: 1, entries: Vec::new() }),
        Err(e) => Err(internal(format!("artwork ledger: {e}"))),
    }
}

fn save(dir: &Path, l: &Ledger) -> RpcResult<()> {
    let bytes = serde_json::to_vec_pretty(l).map_err(|e| internal(e.to_string()))?;
    crate::util::fs::write_atomic(&dir.join("ledger.json"), &bytes, 0o600)
        .map_err(|e| internal(format!("artwork ledger: {e}")))
}

pub(super) fn sha_hex(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}

fn resolve() -> ResolveFlags {
    ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS
}

/// What is at `name` in the grid folder.
pub(super) enum Existing {
    None,
    Regular(Vec<u8>),
    Other,
}

pub(super) fn existing(grid: &OwnedFd, name: &str) -> RpcResult<Existing> {
    match rustix::fs::statat(grid, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(rustix::io::Errno::NOENT) => Ok(Existing::None),
        Err(e) => Err(internal(format!("grid folder: {e}"))),
        Ok(st) => {
            if rustix::fs::FileType::from_raw_mode(st.st_mode) != rustix::fs::FileType::RegularFile {
                return Ok(Existing::Other);
            }
            if u64::try_from(st.st_size).unwrap_or(u64::MAX) > MAX_BACKUP_BYTES {
                return Ok(Existing::Other);
            }
            let fd = rustix::fs::openat2(
                grid,
                name,
                OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
                Mode::empty(),
                resolve(),
            )
            .map_err(|e| internal(format!("grid folder: {e}")))?;
            let mut f = std::fs::File::from(fd);
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut std::io::Read::take(&mut f, MAX_BACKUP_BYTES + 1), &mut buf)
                .map_err(|e| internal(format!("grid folder: {e}")))?;
            Ok(Existing::Regular(buf))
        }
    }
}

/// Write `bytes` as `name` in `dir` (temp file created beneath `dir` without following links,
/// fsync, rename, directory fsync).
pub(super) fn write_into(dir: &OwnedFd, name: &str, bytes: &[u8]) -> RpcResult<()> {
    let tmp = format!(".bathys-art-{}.tmp", crate::util::random::try_hex(8).map_err(|_| internal("no OS randomness"))?);
    let fd = rustix::fs::openat2(
        dir,
        tmp.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o644),
        resolve(),
    )
    .map_err(|e| internal(format!("grid folder: {e}")))?;
    let mut f = std::fs::File::from(fd);
    let r = std::io::Write::write_all(&mut f, bytes).and_then(|()| f.sync_all());
    if let Err(e) = r {
        let _ = rustix::fs::unlinkat(dir, tmp.as_str(), AtFlags::empty());
        return Err(internal(format!("grid folder: {e}")));
    }
    if let Err(e) = rustix::fs::renameat(dir, tmp.as_str(), dir, name) {
        let _ = rustix::fs::unlinkat(dir, tmp.as_str(), AtFlags::empty());
        return Err(internal(format!("grid folder: {e}")));
    }
    let _ = rustix::fs::fsync(dir);
    Ok(())
}

pub(super) fn open_dir_rw(dir: &Path) -> RpcResult<OwnedFd> {
    rustix::fs::open(dir, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
        .map_err(|e| internal(format!("{}: {e}", dir.display())))
}

pub(super) fn ensure_dir(dir: &Path) -> RpcResult<()> {
    std::fs::create_dir_all(dir).map_err(|e| internal(format!("{}: {e}", dir.display())))
}

/// Write `png` for (account, appid, kind) into `grid`, backing up first (blocking).
fn write_artwork(
    grid: &Path,
    backups: &Path,
    account: u32,
    appid: u32,
    kind: ArtworkKind,
    png: &[u8],
) -> RpcResult<()> {
    ensure_dir(grid)?;
    ensure_dir(backups)?;
    let gfd = open_dir_rw(grid)?;
    let bfd = open_dir_rw(backups)?;
    let target = file_name(appid, steam_kind(kind), ImageFormat::Png);
    let jpeg = file_name(appid, steam_kind(kind), ImageFormat::Jpeg);
    let mut ledger = load(backups)?;
    let pos = ledger.entries.iter().position(|e| e.account == account && e.appid == appid && e.kind == kind);
    let mut entry = pos.map(|i| ledger.entries.remove(i)).unwrap_or(Entry {
        account,
        appid,
        kind,
        written: String::new(),
        bytes: 0,
        backups: Vec::new(),
    });
    if ledger.entries.iter().map(|e| e.bytes).sum::<u64>() + png.len() as u64 > MAX_PLUGIN_BYTES {
        return Err(rpc_err(ErrorCode::Equota, "this plugin's artwork takes 2 GiB: reset some first"));
    }
    let first = entry.written.is_empty();
    // Plan: back up the user's files (all of them before the first write; a JPEG that appeared
    // since afterwards), refuse links and other non-regular files.
    let mut saves: Vec<(String, Vec<u8>)> = Vec::new();
    for name in [&target, &jpeg] {
        match existing(&gfd, name)? {
            Existing::None => {}
            Existing::Other => {
                return Err(rpc_err(
                    ErrorCode::Eperm,
                    "the grid folder holds a link or special file for this artwork; it is left alone",
                ))
            }
            Existing::Regular(bytes) => {
                let ours = !first && *name == target && sha_hex(&bytes) == entry.written;
                let saved = entry.backups.iter().any(|b| &b.name == name);
                if !ours && (first || (*name == jpeg && !saved)) {
                    saves.push((name.clone(), bytes));
                }
            }
        }
    }
    let mut new_backups = Vec::new();
    for (name, _) in &saves {
        let file =
            format!("{}-{}.bak", crate::util::random::try_hex(8).map_err(|_| internal("no OS randomness"))?, name);
        new_backups.push(Backup { name: name.clone(), file });
    }
    entry.backups.extend(new_backups.iter().cloned());
    entry.written = sha_hex(png);
    entry.bytes = png.len() as u64;
    ledger.version = 1;
    ledger.entries.push(entry);
    // Record first, then copy the backups, then touch the grid folder.
    save(backups, &ledger)?;
    for ((_, bytes), b) in saves.iter().zip(&new_backups) {
        write_into(&bfd, &b.file, bytes)?;
    }
    match rustix::fs::unlinkat(&gfd, jpeg.as_str(), AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => {}
        Err(e) => return Err(internal(format!("grid folder: {e}"))),
    }
    write_into(&gfd, &target, png)
}

/// Undo the plugin's artwork for (account, appid, kind) (blocking): was there any?
fn reset_artwork(grid: &Path, backups: &Path, account: u32, appid: u32, kind: ArtworkKind) -> RpcResult<bool> {
    let mut ledger = load(backups)?;
    let Some(pos) = ledger.entries.iter().position(|e| e.account == account && e.appid == appid && e.kind == kind)
    else {
        return Ok(false);
    };
    let entry = ledger.entries[pos].clone();
    let target = file_name(appid, steam_kind(kind), ImageFormat::Png);
    if let Ok(gfd) = open_dir_rw(grid) {
        if let Existing::Regular(b) = existing(&gfd, &target)? {
            if sha_hex(&b) == entry.written {
                rustix::fs::unlinkat(&gfd, target.as_str(), AtFlags::empty())
                    .map_err(|e| internal(format!("grid folder: {e}")))?;
            }
        }
        let bfd = open_dir_rw(backups)?;
        for b in &entry.backups {
            if !matches!(existing(&gfd, &b.name)?, Existing::None) {
                // Someone put a file there since: keep theirs, keep the backup.
                continue;
            }
            let data = match existing(&bfd, &b.file)? {
                Existing::Regular(d) => d,
                _ => continue,
            };
            write_into(&gfd, &b.name, &data)?;
            let _ = rustix::fs::unlinkat(&bfd, b.file.as_str(), AtFlags::empty());
        }
    }
    ledger.entries.remove(pos);
    save(backups, &ledger).map(|()| true)
}

fn is_png_or_jpeg(b: &[u8]) -> bool {
    b.starts_with(b"\x89PNG\r\n\x1a\n") || b.starts_with(b"\xFF\xD8\xFF")
}

/// `steam.artwork.set`, for an app the caller checked.
pub async fn set(
    steam: &Steam,
    paths: &Paths,
    media: Arc<dyn Media>,
    plugin: &PluginCtx,
    p: &ArtworkSetParams,
) -> RpcResult<()> {
    let (root, rel) = match p.source() {
        ArtworkSource::Asset(rel) => (plugin.package_dir.clone(), rel.to_owned()),
        ArtworkSource::Files(rel) => {
            if !plugin.has(Permission::FilesPlugin) {
                return Err(rpc_err(ErrorCode::Eperm, "artwork from files/ needs `files.plugin`"));
            }
            (paths.plugin_files_dir(&plugin.id), rel.to_owned())
        }
    };
    let bytes = tokio::task::spawn_blocking(move || {
        files::read_file_capped(&root, &rel, limits::ARTWORK_MAX_BYTES, "the image")
    })
    .await
    .map_err(|e| internal(e.to_string()))??;
    if !is_png_or_jpeg(&bytes) {
        return Err(rpc_err(ErrorCode::Einval, "artwork must be a PNG or JPEG image"));
    }
    let png = media.reencode(bytes, ImageWant::Png).await?;
    if png.mime != "image/png" {
        return Err(internal("the media worker did not return a PNG"));
    }
    let account = steam.current_account_id().await.rpc()?;
    let grid = steam.root().rpc()?.grid_dir(account);
    let backups = backup_dir(paths, plugin);
    let (appid, kind) = (p.appid.0, p.kind);
    tokio::task::spawn_blocking(move || write_artwork(&grid, &backups, account, appid, kind, &png.bytes))
        .await
        .map_err(|e| internal(e.to_string()))?
}

/// `steam.artwork.reset`: did it undo anything? Any app: only the plugin's own record says what there is to undo.
pub async fn reset(steam: &Steam, paths: &Paths, plugin: &PluginCtx, p: &ArtworkResetParams) -> RpcResult<bool> {
    let account = steam.current_account_id().await.rpc()?;
    let grid = steam.root().rpc()?.grid_dir(account);
    let backups = backup_dir(paths, plugin);
    let (appid, kind) = (p.appid.0, p.kind);
    tokio::task::spawn_blocking(move || reset_artwork(&grid, &backups, account, appid, kind))
        .await
        .map_err(|e| internal(e.to_string()))?
}

/// The app's custom logo position, which Steam keeps beside its artwork; an error when it is none of Steam's.
pub async fn logo_position(steam: &Steam, appid: u32) -> RpcResult<Option<String>> {
    let grid = steam.root().rpc()?.grid_dir(steam.current_account_id().await.rpc()?);
    tokio::task::spawn_blocking(move || read_logo_position(&grid, appid)).await.map_err(|e| internal(e.to_string()))?
}

fn read_logo_position(grid: &Path, appid: u32) -> RpcResult<Option<String>> {
    match existing(&open_dir_rw(grid)?, &format!("{appid}.json"))? {
        Existing::None => Ok(None),
        Existing::Regular(b) if b.len() <= 4096 => {
            String::from_utf8(b).map(Some).map_err(|_| internal("the logo position is not text"))
        }
        _ => Err(internal("the logo position is not one Steam wrote")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_logo_position_is_read_whole_or_not_at_all() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("620.json");
        assert_eq!(read_logo_position(d.path(), 620).unwrap(), None);
        std::fs::write(&f, "{\"nVersion\":1}").unwrap();
        assert_eq!(read_logo_position(d.path(), 620).unwrap().as_deref(), Some("{\"nVersion\":1}"));
        std::fs::write(&f, "x".repeat(4097)).unwrap();
        assert!(read_logo_position(d.path(), 620).is_err());
        std::fs::remove_file(&f).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", &f).unwrap();
        assert!(read_logo_position(d.path(), 620).is_err());
    }

    #[test]
    fn set_backs_up_then_reset_restores() {
        let d = tempfile::tempdir().unwrap();
        let grid = d.path().join("grid");
        let bk = d.path().join("backup");
        std::fs::create_dir_all(&grid).unwrap();
        std::fs::write(grid.join("620p.png"), b"user png").unwrap();
        std::fs::write(grid.join("620p.jpg"), b"user jpg").unwrap();
        write_artwork(&grid, &bk, 7, 620, ArtworkKind::Grid, b"ours 1").unwrap();
        assert_eq!(std::fs::read(grid.join("620p.png")).unwrap(), b"ours 1");
        assert!(!grid.join("620p.jpg").exists(), "Steam prefers .jpg: it is moved aside");
        // A second set replaces ours without backing ours up.
        write_artwork(&grid, &bk, 7, 620, ArtworkKind::Grid, b"ours 2").unwrap();
        assert_eq!(load(&bk).unwrap().entries[0].backups.len(), 2);
        reset_artwork(&grid, &bk, 7, 620, ArtworkKind::Grid).unwrap();
        assert_eq!(std::fs::read(grid.join("620p.png")).unwrap(), b"user png");
        assert_eq!(std::fs::read(grid.join("620p.jpg")).unwrap(), b"user jpg");
        assert!(load(&bk).unwrap().entries.is_empty());
        // Reset again: nothing to do.
        assert!(!reset_artwork(&grid, &bk, 7, 620, ArtworkKind::Grid).unwrap());
        // What the plugin wrote before counts, but not what this write replaces.
        write_artwork(&grid, &bk, 7, 620, ArtworkKind::Grid, b"ours").unwrap();
        let mut l = load(&bk).unwrap();
        l.entries[0].bytes = MAX_PLUGIN_BYTES;
        save(&bk, &l).unwrap();
        let e = write_artwork(&grid, &bk, 7, 620, ArtworkKind::Hero, b"ours").unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        write_artwork(&grid, &bk, 7, 620, ArtworkKind::Grid, b"ours").unwrap();
    }

    #[test]
    fn reset_removes_when_there_was_nothing_and_keeps_changed_files() {
        let d = tempfile::tempdir().unwrap();
        let grid = d.path().join("grid");
        let bk = d.path().join("backup");
        write_artwork(&grid, &bk, 7, 70, ArtworkKind::Hero, b"ours").unwrap();
        assert!(grid.join("70_hero.png").exists());
        reset_artwork(&grid, &bk, 7, 70, ArtworkKind::Hero).unwrap();
        assert!(!grid.join("70_hero.png").exists());
        // The user replaced ours: reset leaves theirs.
        write_artwork(&grid, &bk, 7, 70, ArtworkKind::Logo, b"ours").unwrap();
        std::fs::write(grid.join("70_logo.png"), b"theirs").unwrap();
        reset_artwork(&grid, &bk, 7, 70, ArtworkKind::Logo).unwrap();
        assert_eq!(std::fs::read(grid.join("70_logo.png")).unwrap(), b"theirs");
    }

    #[test]
    fn links_in_the_grid_folder_are_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let grid = d.path().join("grid");
        std::fs::create_dir_all(&grid).unwrap();
        std::fs::write(d.path().join("elsewhere"), b"x").unwrap();
        std::os::unix::fs::symlink(d.path().join("elsewhere"), grid.join("620_icon.png")).unwrap();
        let e = write_artwork(&grid, &d.path().join("bk"), 7, 620, ArtworkKind::Icon, b"ours").unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        assert_eq!(std::fs::read(d.path().join("elsewhere")).unwrap(), b"x");
        assert!(std::fs::symlink_metadata(grid.join("620_icon.png")).unwrap().file_type().is_symlink());
    }
}
