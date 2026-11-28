// SPDX-License-Identifier: GPL-2.0-or-later
//! File helpers: bounded reads, VDF loading and crash-safe writes.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{Error, Result};
use crate::vdf;

/// Largest text VDF we read (`localconfig.vdf` of a big library is a few MB).
pub(crate) const MAX_TEXT_VDF: u64 = 64 * 1024 * 1024;

/// Read a whole file, refusing anything larger than `max` bytes.
pub(crate) fn read_bounded(path: &Path, max: u64) -> Result<Vec<u8>> {
    let f = File::open(path).map_err(|e| Error::io("open", path, e))?;
    let mut buf = Vec::new();
    f.take(max + 1).read_to_end(&mut buf).map_err(|e| Error::io("read", path, e))?;
    if buf.len() as u64 > max {
        return Err(Error::InvalidArgument(format!("{} is larger than {max} bytes", path.display())));
    }
    Ok(buf)
}

/// Read and parse a text KeyValues file of at most `max` bytes. Invalid UTF-8 is replaced, like
/// Steam tolerates.
pub(crate) fn read_text_vdf_max(path: &Path, max: u64) -> Result<vdf::text::Object> {
    let bytes = read_bounded(path, max)?;
    let text = String::from_utf8_lossy(&bytes);
    vdf::text::parse(&text).map_err(|source| Error::TextVdf { path: path.to_owned(), source })
}

/// Read a text KeyValues file of at most [`MAX_TEXT_VDF`] bytes; a missing file is `Ok(None)`.
pub(crate) fn read_text_vdf_opt(path: &Path) -> Result<Option<vdf::text::Object>> {
    read_text_vdf_opt_max(path, MAX_TEXT_VDF)
}

/// [`read_text_vdf_opt`] with an explicit size limit.
pub(crate) fn read_text_vdf_opt_max(path: &Path, max: u64) -> Result<Option<vdf::text::Object>> {
    match read_text_vdf_max(path, max) {
        Ok(o) => Ok(Some(o)),
        Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// A name that is unique within this process run and unlikely to collide across processes.
pub(crate) fn unique_suffix() -> String {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{}-{}-{}", std::process::id(), nanos, COUNTER.fetch_add(1, Ordering::Relaxed))
}

fn fsync_dir(dir: &Path) -> Result<()> {
    let d = File::open(dir).map_err(|e| Error::io("open", dir, e))?;
    d.sync_all().map_err(|e| Error::io("fsync", dir, e))
}

/// Write `data` to `path` atomically: write a temp file in the same directory, fsync it, copy
/// the permissions of the file being replaced, rename over `path` and fsync the directory.
/// Readers see either the old or the new content, never a mix. The parent directory must exist.
///
/// If `path` is a symlink to an existing file (users sync `shortcuts.vdf` that way), the file it
/// points to is replaced and the link is kept; renaming over the link itself would silently
/// detach it. Use [`atomic_write_nofollow`] for files Bathysphere owns.
pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> Result<()> {
    let resolved;
    let path = match fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_symlink() => match fs::canonicalize(path) {
            Ok(target) => {
                resolved = target;
                resolved.as_path()
            }
            // A dangling link holds no data; replace it.
            Err(_) => path,
        },
        _ => path,
    };
    atomic_write_nofollow(path, data)
}

/// [`atomic_write`] that never follows a symlink at `path`: a link there is replaced by the
/// new file, and the file it pointed to is left alone.
pub(crate) fn atomic_write_nofollow(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name =
        path.file_name().ok_or_else(|| Error::InvalidArgument(format!("{} has no file name", path.display())))?;
    let tmp: PathBuf = dir.join(format!(".{}.bathys-tmp-{}", name.to_string_lossy(), unique_suffix()));
    let result = (|| {
        let mut f =
            OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| Error::io("create", &tmp, e))?;
        f.write_all(data).map_err(|e| Error::io("write", &tmp, e))?;
        // The mode of the file being replaced (never of a symlink's target).
        if let Some(meta) = fs::symlink_metadata(path).ok().filter(|m| m.is_file()) {
            let mode = meta.permissions().mode() & 0o7777;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)).map_err(|e| Error::io("chmod", &tmp, e))?;
        }
        f.sync_all().map_err(|e| Error::io("fsync", &tmp, e))?;
        drop(f);
        fs::rename(&tmp, path).map_err(|e| Error::io("rename", path, e))?;
        fsync_dir(dir)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Copy `from` (following a symlinked `from`, as [`atomic_write`] does) to `backup` once: if
/// anything is already at `backup` (a file, a directory, or a symlink, which is never followed),
/// nothing is written, so the first backup is kept and a file Bathysphere did not make is never
/// replaced. The copy is complete or absent (a fsynced temp file hard-linked into place, which
/// fails rather than replace anything). `Ok(true)` when this call created the backup;
/// `Ok(false)` when one was there already or `from` does not exist.
pub(crate) fn backup_once(from: &Path, backup: &Path) -> Result<bool> {
    if entry_exists(backup) {
        return Ok(false);
    }
    let data = match fs::read(from) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(Error::io("read", from, e)),
    };
    let mode = fs::metadata(from).map(|m| m.permissions().mode() & 0o777).unwrap_or(0o600);
    let dir = backup.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name =
        backup.file_name().ok_or_else(|| Error::InvalidArgument(format!("{} has no file name", backup.display())))?;
    let tmp: PathBuf = dir.join(format!(".{}.bathys-tmp-{}", name.to_string_lossy(), unique_suffix()));
    let result = (|| {
        let mut f =
            OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| Error::io("create", &tmp, e))?;
        f.write_all(&data).map_err(|e| Error::io("write", &tmp, e))?;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(mode)).map_err(|e| Error::io("chmod", &tmp, e))?;
        f.sync_all().map_err(|e| Error::io("fsync", &tmp, e))?;
        drop(f);
        let created = match fs::hard_link(&tmp, backup) {
            Ok(()) => true,
            // Something appeared at `backup` meanwhile: it stays.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            // No hard links on this filesystem: O_CREAT|O_EXCL, which does not follow a symlink
            // either.
            Err(_) => match OpenOptions::new().write(true).create_new(true).open(backup) {
                Ok(mut b) => {
                    b.write_all(&data).map_err(|e| Error::io("write", backup, e))?;
                    fs::set_permissions(backup, fs::Permissions::from_mode(mode))
                        .map_err(|e| Error::io("chmod", backup, e))?;
                    b.sync_all().map_err(|e| Error::io("fsync", backup, e))?;
                    true
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
                Err(e) => return Err(Error::io("create", backup, e)),
            },
        };
        fsync_dir(dir)?;
        Ok(created)
    })();
    let _ = fs::remove_file(&tmp);
    result
}

/// Copy `from` to `to` (atomically replacing `to`, never following a symlink at `to`) and fsync
/// the copy.
pub(crate) fn copy_synced(from: &Path, to: &Path) -> Result<()> {
    let data = fs::read(from).map_err(|e| Error::io("read", from, e))?;
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io("create dir", parent, e))?;
    }
    atomic_write_nofollow(to, &data)
}

/// Move a file (or a symlink, as a link), falling back to copy + remove across filesystems.
/// Both directories are fsynced.
pub(crate) fn move_file(from: &Path, to: &Path) -> Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io("create dir", parent, e))?;
    }
    match fs::rename(from, to) {
        Ok(()) => {}
        Err(e) if e.raw_os_error() == Some(18) => {
            // EXDEV: different filesystems. A symlink is recreated as a link (copying would
            // follow it, and fail for a dangling one).
            let is_link = fs::symlink_metadata(from).is_ok_and(|m| m.file_type().is_symlink());
            if is_link {
                let target = fs::read_link(from).map_err(|e| Error::io("read link", from, e))?;
                std::os::unix::fs::symlink(&target, to).map_err(|e| Error::io("symlink", to, e))?;
            } else {
                copy_synced(from, to)?;
            }
            fs::remove_file(from).map_err(|e| Error::io("remove", from, e))?;
        }
        Err(e) => return Err(Error::io("rename", from, e)),
    }
    for dir in [to.parent(), from.parent()].into_iter().flatten().filter(|d| !d.as_os_str().is_empty()) {
        fsync_dir(dir)?;
    }
    Ok(())
}

/// True if something (a file, directory or symlink, even a dangling one) exists at `path`.
pub(crate) fn entry_exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// Write a JSON state file atomically, creating its directory.
pub(crate) fn write_json<T: serde::Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io("create dir", parent, e))?;
    }
    let data =
        serde_json::to_vec_pretty(value).map_err(|e| Error::State { path: path.to_owned(), message: e.to_string() })?;
    atomic_write(path, &data)
}

/// Read a JSON state file; a missing file yields `T::default()`.
pub(crate) fn read_json<T: serde::de::DeserializeOwned + Default>(path: &Path) -> Result<T> {
    match fs::read(path) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| Error::State { path: path.to_owned(), message: e.to_string() })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(Error::io("read", path, e)),
    }
}

/// Seconds since the Unix epoch.
pub(crate) fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_keeps_the_mode_and_leaves_no_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f.vdf");
        atomic_write(&p, b"one").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
        atomic_write(&p, b"two").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("bathys-tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn the_first_backup_is_kept_and_nothing_at_the_backup_path_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f.vdf");
        let b = dir.path().join("f.vdf.bak");
        assert!(!backup_once(&p, &b).unwrap(), "no backup of a file that does not exist");
        assert!(!b.exists());
        fs::write(&p, b"original").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(backup_once(&p, &b).unwrap());
        assert_eq!(fs::read(&b).unwrap(), b"original");
        assert_eq!(fs::metadata(&b).unwrap().permissions().mode() & 0o777, 0o640);
        // Later changes never replace the first backup.
        atomic_write(&p, b"second").unwrap();
        assert!(!backup_once(&p, &b).unwrap());
        assert_eq!(fs::read(&b).unwrap(), b"original");
        // A file Bathysphere did not make stays as it is.
        let b2 = dir.path().join("g.bak");
        fs::write(&b2, b"the user's own file").unwrap();
        assert!(!backup_once(&p, &b2).unwrap());
        assert_eq!(fs::read(&b2).unwrap(), b"the user's own file");
        // A symlink at the backup path is never followed: its target is untouched, and so is a
        // dangling link's (nothing is created through it).
        let victim = dir.path().join("victim");
        fs::write(&victim, b"precious").unwrap();
        let link = dir.path().join("h.bak");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        assert!(!backup_once(&p, &link).unwrap());
        assert_eq!(fs::read(&victim).unwrap(), b"precious");
        let dangling = dir.path().join("i.bak");
        let nowhere = dir.path().join("nowhere");
        std::os::unix::fs::symlink(&nowhere, &dangling).unwrap();
        assert!(!backup_once(&p, &dangling).unwrap());
        assert!(!nowhere.exists(), "nothing written through a dangling link");
        // A directory there stays too.
        let d = dir.path().join("j.bak");
        fs::create_dir(&d).unwrap();
        assert!(!backup_once(&p, &d).unwrap());
        assert!(d.is_dir());
        let leftovers = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("bathys-tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn copy_synced_replaces_a_symlink_at_the_destination_not_its_target() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        fs::write(&from, b"new").unwrap();
        let victim = dir.path().join("victim");
        fs::write(&victim, b"precious").unwrap();
        let to = dir.path().join("to");
        std::os::unix::fs::symlink(&victim, &to).unwrap();
        copy_synced(&from, &to).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"precious", "the link's target is untouched");
        assert!(!fs::symlink_metadata(&to).unwrap().file_type().is_symlink());
        assert_eq!(fs::read(&to).unwrap(), b"new");
    }

    #[test]
    fn bounded_read() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("big");
        fs::write(&p, vec![b'a'; 11]).unwrap();
        assert!(read_bounded(&p, 10).is_err());
        assert_eq!(read_bounded(&p, 11).unwrap().len(), 11);
    }
}
