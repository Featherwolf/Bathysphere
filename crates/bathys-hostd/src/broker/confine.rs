// SPDX-License-Identifier: GPL-2.0-or-later
//! File access confined beneath a directory descriptor, for the plugin's `files/` directory
//! (§5.3 `fs.*`, `net.fetch` `saveTo`) and its package directory (`plugin.asset.read`).
//!
//! Paths are package paths (§3.2: relative, no `.`/`..`, no hidden or empty segments), checked
//! again here. They are opened with `openat2(RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS |
//! RESOLVE_NO_MAGICLINKS)`; on kernels without `openat2` (before 5.6) each component is opened
//! with `openat(O_NOFOLLOW)` instead, which gives the same guarantee for package paths. A
//! symlink anywhere on the path fails with `ELOOP`, mapped to `EPERM`. Files are opened with
//! `O_NONBLOCK` so a FIFO can never stall hostd, and checked to be regular files after `fstat`.

use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering};

use rustix::fs::{AtFlags, FileType, Mode, OFlags, ResolveFlags, Stat};

use crate::types::{rpc_err, ErrorCode, RpcError};

const OPENAT2_UNKNOWN: u8 = 0;
const OPENAT2_YES: u8 = 1;
const OPENAT2_NO: u8 = 2;
static OPENAT2: AtomicU8 = AtomicU8::new(OPENAT2_UNKNOWN);

/// Directory open flags: readable (listing, `fsync`), never following a symlink.
pub fn dir_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}

/// Open an absolute or hostd-built directory path (the `files/` root, a package directory)
/// without following a symlink in its last component.
pub fn open_dir(path: &Path) -> io::Result<OwnedFd> {
    rustix::fs::open(path, dir_flags(), Mode::empty()).map_err(io::Error::from)
}

fn check_rel(rel: &str) -> io::Result<()> {
    if bathys_proto::rules::is_package_path(rel) {
        Ok(())
    } else {
        Err(io::Error::new(io::ErrorKind::InvalidInput, "not a package path"))
    }
}

/// Open `rel` beneath `root` with `flags` (`O_NOFOLLOW` and `O_CLOEXEC` are always added).
pub fn open_beneath(root: BorrowedFd<'_>, rel: &str, flags: OFlags, mode: Mode) -> io::Result<OwnedFd> {
    check_rel(rel)?;
    let flags = flags | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    if OPENAT2.load(Ordering::Relaxed) != OPENAT2_NO {
        let resolve = ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS;
        match rustix::fs::openat2(root, rel, flags, mode, resolve) {
            Ok(fd) => {
                OPENAT2.store(OPENAT2_YES, Ordering::Relaxed);
                return Ok(fd);
            }
            Err(rustix::io::Errno::NOSYS) => OPENAT2.store(OPENAT2_NO, Ordering::Relaxed),
            // A symlinked component can surface as `ENOTDIR`; the walk tells it from a file.
            Err(rustix::io::Errno::NOTDIR) => return walk_open(root, rel, flags, mode),
            Err(e) => return Err(e.into()),
        }
    }
    walk_open(root, rel, flags, mode)
}

/// `openat(base, name, flags | O_NOFOLLOW)`, reporting a symlink as `ELOOP` also where the
/// kernel says `ENOTDIR` (`O_DIRECTORY | O_NOFOLLOW` on a symlink).
fn openat_nofollow(base: BorrowedFd<'_>, name: &str, flags: OFlags, mode: Mode) -> io::Result<OwnedFd> {
    match rustix::fs::openat(base, name, flags | OFlags::NOFOLLOW | OFlags::CLOEXEC, mode) {
        Ok(fd) => Ok(fd),
        Err(rustix::io::Errno::NOTDIR) => {
            let link = rustix::fs::statat(base, name, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|st| FileType::from_raw_mode(st.st_mode) == FileType::Symlink);
            Err(if link { rustix::io::Errno::LOOP } else { rustix::io::Errno::NOTDIR }.into())
        }
        Err(e) => Err(e.into()),
    }
}

/// The `openat(O_NOFOLLOW)` walk used without `openat2`.
fn walk_open(root: BorrowedFd<'_>, rel: &str, flags: OFlags, mode: Mode) -> io::Result<OwnedFd> {
    let segs: Vec<&str> = rel.split('/').collect();
    let (last, dirs) = segs.split_last().ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut cur: Option<OwnedFd> = None;
    for seg in dirs {
        let base = cur.as_ref().map_or(root, |f| f.as_fd());
        cur = Some(openat_nofollow(base, seg, dir_flags(), Mode::empty())?);
    }
    let base = cur.as_ref().map_or(root, |f| f.as_fd());
    openat_nofollow(base, last, flags, mode)
}

/// Create the directory chain `rel` beneath `root` (each 0700, existing ones kept) and open
/// the last one. A component that is a file fails with `ENOTDIR`, a symlink with `ELOOP`.
pub fn mkdirs_beneath(root: BorrowedFd<'_>, rel: &str) -> io::Result<OwnedFd> {
    check_rel(rel)?;
    let mut cur: Option<OwnedFd> = None;
    for seg in rel.split('/') {
        let base = cur.as_ref().map_or(root, |f| f.as_fd());
        match rustix::fs::mkdirat(base, seg, Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
        cur = Some(openat_nofollow(base, seg, dir_flags(), Mode::empty())?);
    }
    cur.ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))
}

/// How many of the parent directories of `rel` do not exist yet (what [`parent_of`] with
/// `create` would make), found without creating anything. A component that is a file fails
/// with `ENOTDIR`, a symlink with `ELOOP`.
pub fn missing_parents(root: BorrowedFd<'_>, rel: &str) -> io::Result<usize> {
    check_rel(rel)?;
    let Some((dir, _)) = rel.rsplit_once('/') else { return Ok(0) };
    let segs: Vec<&str> = dir.split('/').collect();
    let mut cur: Option<OwnedFd> = None;
    for (i, seg) in segs.iter().enumerate() {
        let base = cur.as_ref().map_or(root, |f| f.as_fd());
        if stat_at(base, seg)?.is_none() {
            return Ok(segs.len() - i);
        }
        cur = Some(openat_nofollow(base, seg, dir_flags(), Mode::empty())?);
    }
    Ok(0)
}

/// `rel` split into its parent directory (opened beneath `root`; `root` itself duplicated for a
/// top-level name) and its last segment. `create` makes missing parents.
pub fn parent_of(root: BorrowedFd<'_>, rel: &str, create: bool) -> io::Result<(OwnedFd, String)> {
    check_rel(rel)?;
    match rel.rsplit_once('/') {
        Some((dir, name)) => {
            let fd =
                if create { mkdirs_beneath(root, dir)? } else { open_beneath(root, dir, dir_flags(), Mode::empty())? };
            Ok((fd, name.to_owned()))
        }
        None => Ok((rustix::io::dup(root)?, rel.to_owned())),
    }
}

/// `fstatat(dir, name, AT_SYMLINK_NOFOLLOW)`; `None` when it does not exist.
pub fn stat_at(dir: BorrowedFd<'_>, name: &str) -> io::Result<Option<Stat>> {
    match rustix::fs::statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(s) => Ok(Some(s)),
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// What a stat result is, as the `fs.*` methods see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A regular file of this size.
    File(u64),
    /// A directory.
    Dir,
    /// A symlink (never followed).
    Symlink,
    /// A FIFO, socket or device.
    Other,
}

/// The kind of `st`.
pub fn kind(st: &Stat) -> Kind {
    match FileType::from_raw_mode(st.st_mode) {
        FileType::RegularFile => Kind::File(u64::try_from(st.st_size).unwrap_or(0)),
        FileType::Directory => Kind::Dir,
        FileType::Symlink => Kind::Symlink,
        _ => Kind::Other,
    }
}

/// Modification time of `st` in Unix ms (0 for times before 1970).
// The field types differ between architectures.
#[allow(clippy::useless_conversion)]
pub fn mtime_ms(st: &Stat) -> u64 {
    let s = u64::try_from(st.st_mtime).unwrap_or(0);
    let ns = u64::try_from(st.st_mtime_nsec).unwrap_or(0);
    s.saturating_mul(1000).saturating_add(ns / 1_000_000)
}

/// What a confined operation was doing, for the error message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// Reading, listing or stat: a missing parent is "not found".
    Read,
    /// Writing: a parent that is a file is `EINVAL`.
    Write,
}

/// Map a confined-I/O error onto §5.2 codes with messages that carry no path: a symlink or an
/// escape attempt is `EPERM`; a missing file `ENOENT`; a file where a directory is needed
/// `ENOENT` when reading, `EINVAL` when writing; a full disk `EQUOTA`.
pub fn map_io(e: io::Error, op: Op) -> RpcError {
    use rustix::io::Errno;
    let errno = e.raw_os_error().map(Errno::from_raw_os_error);
    match errno {
        Some(Errno::LOOP) => rpc_err(ErrorCode::Eperm, "a symlink is on the path (symlinks are never followed)"),
        Some(Errno::XDEV) => rpc_err(ErrorCode::Eperm, "the path leaves the plugin's directory"),
        Some(Errno::NOENT) => rpc_err(ErrorCode::Enoent, "no such file or directory"),
        Some(Errno::NOTDIR) if op == Op::Read => rpc_err(ErrorCode::Enoent, "no such file or directory"),
        Some(Errno::NOTDIR) => rpc_err(ErrorCode::Einval, "a parent of the path is a file"),
        Some(Errno::ISDIR) => rpc_err(ErrorCode::Einval, "the path is a directory"),
        Some(Errno::NAMETOOLONG) => rpc_err(ErrorCode::Einval, "a name on the path is too long"),
        Some(Errno::NOSPC | Errno::DQUOT | Errno::FBIG) => rpc_err(ErrorCode::Equota, "the disk is full"),
        Some(Errno::ACCESS | Errno::PERM) => rpc_err(ErrorCode::Eperm, "permission denied"),
        _ if e.kind() == io::ErrorKind::InvalidInput => rpc_err(ErrorCode::Einval, "not a package path"),
        _ => rpc_err(ErrorCode::Einternal, format!("file operation failed: {}", e.kind())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn root(d: &Path) -> OwnedFd {
        open_dir(d).unwrap()
    }

    #[test]
    fn symlinks_anywhere_on_the_path_are_refused() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret"), b"x").unwrap();
        std::fs::create_dir(d.path().join("a")).unwrap();
        symlink(outside.path(), d.path().join("a/link")).unwrap();
        symlink(outside.path().join("secret"), d.path().join("file")).unwrap();
        let r = root(d.path());
        for rel in ["a/link/secret", "file"] {
            let e = open_beneath(r.as_fd(), rel, OFlags::RDONLY, Mode::empty()).unwrap_err();
            assert_eq!(map_io(e, Op::Read).code, ErrorCode::Eperm, "{rel}");
        }
        let e = mkdirs_beneath(r.as_fd(), "a/link/deeper").unwrap_err();
        assert_eq!(map_io(e, Op::Write).code, ErrorCode::Eperm);
        assert!(!outside.path().join("deeper").exists());
    }

    #[test]
    fn traversal_and_hidden_paths_never_reach_the_kernel() {
        let d = tempfile::tempdir().unwrap();
        let r = root(d.path());
        for rel in ["../x", "/etc/passwd", "a/../../x", ".hidden", "a//b", "", "a/./b", "a\\b"] {
            let e = open_beneath(r.as_fd(), rel, OFlags::RDONLY, Mode::empty()).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{rel}");
        }
    }

    #[test]
    fn the_walk_fallback_matches_openat2() {
        let d = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        std::fs::write(d.path().join("a/b/f"), b"ok").unwrap();
        symlink(outside.path(), d.path().join("a/l")).unwrap();
        let r = root(d.path());
        let f = walk_open(r.as_fd(), "a/b/f", OFlags::RDONLY | OFlags::NOFOLLOW, Mode::empty()).unwrap();
        assert!(matches!(kind(&rustix::fs::fstat(&f).unwrap()), Kind::File(2)));
        let e = walk_open(r.as_fd(), "a/l/x", OFlags::RDONLY | OFlags::NOFOLLOW, Mode::empty()).unwrap_err();
        assert_eq!(map_io(e, Op::Read).code, ErrorCode::Eperm);
        let e = walk_open(r.as_fd(), "a/b/f/g", OFlags::RDONLY | OFlags::NOFOLLOW, Mode::empty()).unwrap_err();
        assert_eq!(map_io(e, Op::Read).code, ErrorCode::Enoent);
    }

    #[test]
    fn parents_are_created_and_files_in_the_way_are_reported() {
        let d = tempfile::tempdir().unwrap();
        let r = root(d.path());
        let (p, name) = parent_of(r.as_fd(), "x/y/z.txt", true).unwrap();
        assert_eq!(name, "z.txt");
        assert!(stat_at(p.as_fd(), "z.txt").unwrap().is_none());
        assert!(d.path().join("x/y").is_dir());
        std::fs::write(d.path().join("file"), b"").unwrap();
        let e = parent_of(r.as_fd(), "file/z", true).unwrap_err();
        assert_eq!(map_io(e, Op::Write).code, ErrorCode::Einval);
        let e = parent_of(r.as_fd(), "file/z", false).unwrap_err();
        assert_eq!(map_io(e, Op::Read).code, ErrorCode::Enoent);
    }
}
