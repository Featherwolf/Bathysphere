// SPDX-License-Identifier: GPL-2.0-or-later
//! Crash-safe file-system helpers: atomic writes, atomic symlink replacement, atomic directory
//! exchange, advisory locks.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub use crate::package::extract::{fsync_dir, remove_tree};

/// Prefix of temporary names (recovery removes leftovers).
pub const TEMP_PREFIX: &str = crate::package::extract::TEMP_PREFIX;

fn parent_of(path: &Path) -> io::Result<&Path> {
    match path.parent() {
        // A bare relative file name lives in the current directory.
        Some(p) if p.as_os_str().is_empty() => Ok(Path::new(".")),
        Some(p) => Ok(p),
        None => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no parent", path.display()),
        )),
    }
}

fn file_name_of(path: &Path) -> io::Result<String> {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_owned)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{} has no file name", path.display()),
            )
        })
}

/// Write `bytes` to `path` atomically: a temporary file in the same directory (created with
/// `O_EXCL`, mode `mode`), fsync, rename over `path`, fsync the directory.
pub fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let dir = parent_of(path)?;
    let name = file_name_of(path)?;
    let mut tmp = tempfile::Builder::new()
        .prefix(&format!("{TEMP_PREFIX}{name}."))
        .permissions(fs::Permissions::from_mode(mode))
        .tempfile_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.as_file()
        .set_permissions(fs::Permissions::from_mode(mode))?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    fsync_dir(dir)
}

/// Point the symlink `link` at `target` atomically (a temporary symlink renamed over it).
pub fn replace_symlink(link: &Path, target: &Path) -> io::Result<()> {
    let dir = parent_of(link)?;
    let name = file_name_of(link)?;
    let tmp: PathBuf = tempfile::Builder::new()
        .prefix(&format!("{TEMP_PREFIX}{name}."))
        .make_in(dir, |p| std::os::unix::fs::symlink(target, p))?
        .into_temp_path()
        .keep()
        .map_err(|e| e.error)?;
    if let Err(e) = fs::rename(&tmp, link) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    fsync_dir(dir)
}

/// Exchange two paths atomically (`renameat2(RENAME_EXCHANGE)`). `Unsupported` when the file
/// system cannot.
pub fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    match renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE) {
        Ok(()) => Ok(()),
        Err(e)
            if e == rustix::io::Errno::INVAL
                || e == rustix::io::Errno::NOSYS
                || e == rustix::io::Errno::OPNOTSUPP =>
        {
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "RENAME_EXCHANGE not supported",
            ))
        }
        Err(e) => Err(e.into()),
    }
}

/// An exclusive advisory lock (`flock`) held until dropped.
#[derive(Debug)]
pub struct DirLock {
    _file: File,
}

impl DirLock {
    /// Block until the lock file `path` (created 0600 if missing) is exclusively locked.
    pub fn exclusive(path: &Path) -> io::Result<DirLock> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(path)?;
        rustix::fs::flock(&file, rustix::fs::FlockOperation::LockExclusive)?;
        Ok(DirLock { _file: file })
    }
}

/// Create a directory (and parents) with `mode` for the last component.
pub fn ensure_dir(path: &Path, mode: u32) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} exists and is not a directory", path.display()),
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir_all(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(mode))
        }
        Err(e) => Err(e),
    }
}

/// A fresh, unused name `prefix<random>` inside `dir` (nothing is created).
pub fn fresh_name(dir: &Path, prefix: &str) -> io::Result<PathBuf> {
    // Create and remove a placeholder so the random part is chosen the same way tempfile does.
    let p = tempfile::Builder::new()
        .prefix(prefix)
        .make_in(dir, |p| fs::create_dir(p))?
        .into_temp_path()
        .keep()
        .map_err(|e| e.error)?;
    fs::remove_dir(&p)?;
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_and_symlink() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x.json");
        atomic_write(&f, b"one", 0o600).unwrap();
        atomic_write(&f, b"two", 0o600).unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"two");
        assert_eq!(
            fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let l = d.path().join("current");
        replace_symlink(&l, Path::new("1.0.0")).unwrap();
        replace_symlink(&l, Path::new("2.0.0")).unwrap();
        assert_eq!(fs::read_link(&l).unwrap(), Path::new("2.0.0"));
        let names: Vec<String> = fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert!(
            names.iter().all(|n| !n.starts_with(TEMP_PREFIX)),
            "{names:?}"
        );
        assert_eq!(parent_of(Path::new("bare.json")).unwrap(), Path::new("."));
        assert_eq!(parent_of(Path::new("a/b.json")).unwrap(), Path::new("a"));
    }

    #[test]
    fn exchange_dirs() {
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        fs::create_dir(&a).unwrap();
        fs::create_dir(&b).unwrap();
        fs::write(a.join("f"), b"A").unwrap();
        fs::write(b.join("f"), b"B").unwrap();
        match exchange(&a, &b) {
            Ok(()) => assert_eq!(fs::read(a.join("f")).unwrap(), b"B"),
            Err(e) => assert_eq!(e.kind(), io::ErrorKind::Unsupported),
        }
    }

    #[test]
    fn lock_is_exclusive_across_handles() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(".lock");
        let g = DirLock::exclusive(&p).unwrap();
        let f = OpenOptions::new().read(true).open(&p).unwrap();
        assert!(
            rustix::fs::flock(&f, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_err()
        );
        drop(g);
        assert!(
            rustix::fs::flock(&f, rustix::fs::FlockOperation::NonBlockingLockExclusive).is_ok()
        );
    }
}
