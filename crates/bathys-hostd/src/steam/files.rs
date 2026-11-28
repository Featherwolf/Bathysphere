// SPDX-License-Identifier: GPL-2.0-or-later
//! Confined file reads: `fs.home.*`, `fs.system.*` and `steam.gamefiles.*` (§3.3, §5.3).
//!
//! Every path below a root is opened with `openat2` and `RESOLVE_BENEATH |
//! RESOLVE_NO_SYMLINKS | RESOLVE_NO_MAGICLINKS`, so a symlink anywhere below the root (or a
//! `..` that escapes it) fails with `ELOOP`/`EXDEV`, which is `EPERM`. The root itself (`$HOME`,
//! `/`, a game's install folder chosen by Steam's own files) is opened normally. A file is first
//! opened with `O_PATH` and checked (type, size, mode) without being opened for reading, so a
//! declared path that turns out to be a FIFO or a device is never opened for I/O; then it is
//! reopened for reading and the inode compared, so a swap between the two opens is refused.
//! A kernel without `openat2` refuses (`ENOTSUP`): there is no fallback that could follow a
//! symlink (fail closed).
//!
//! All functions here are blocking; callers run them with `tokio::task::spawn_blocking`.

use std::ffi::CStr;
use std::fs::{File, Metadata};
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileExt, MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use base64::Engine as _;
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, ResolveFlags};
use rustix::io::Errno;
use serde_json::Value;

use bathys_proto::rpc::broker::{
    gamefiles_prefix_denied, glob_matches, limits, Encoding, FileVersion, FoundFile, FoundFiles, FsStat, GamefilesData,
};
use bathys_proto::rpc::MAX_INLINE_PAYLOAD_BYTES;

use crate::types::{internal, rpc_err, ErrorCode, RpcResult};

/// The resolve flags of every confined open.
fn resolve() -> ResolveFlags {
    ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_MAGICLINKS
}

/// Map an `openat2` error for `what` (never the plugin's path text, only a label).
fn open_err(e: Errno, what: &str) -> crate::types::RpcError {
    match e {
        Errno::NOENT | Errno::NOTDIR => rpc_err(ErrorCode::Enoent, format!("{what} does not exist")),
        Errno::LOOP | Errno::XDEV => rpc_err(ErrorCode::Eperm, format!("{what} goes through a symbolic link")),
        Errno::ACCESS | Errno::PERM => rpc_err(ErrorCode::Eperm, format!("{what} is not readable")),
        Errno::NOSYS => rpc_err(ErrorCode::Enotsup, "this kernel has no openat2; confined reads are refused"),
        Errno::NAMETOOLONG => rpc_err(ErrorCode::Einval, format!("{what}: the path is too long")),
        other => internal(format!("{what}: {other}")),
    }
}

/// Open a root directory (following symlinks: the root is chosen by the host, not the plugin).
pub fn open_root(dir: &Path, what: &str) -> RpcResult<OwnedFd> {
    rustix::fs::open(dir, OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
        .map_err(|e| open_err(e, what))
}

/// Open `rel` below `root` with the confined resolve flags.
fn open_below(root: &OwnedFd, rel: &str, flags: OFlags, what: &str) -> RpcResult<OwnedFd> {
    // openat2 refuses any flag beside O_DIRECTORY, O_NOFOLLOW and O_CLOEXEC with O_PATH.
    let extra = if flags.contains(OFlags::PATH) { OFlags::CLOEXEC } else { OFlags::CLOEXEC | OFlags::NOCTTY };
    rustix::fs::openat2(root, rel, flags | extra, Mode::empty(), resolve()).map_err(|e| open_err(e, what))
}

fn meta(fd: OwnedFd) -> RpcResult<(File, Metadata)> {
    let f = File::from(fd);
    let m = f.metadata().map_err(|e| internal(format!("stat failed: {e}")))?;
    Ok((f, m))
}

fn modified_ms(m: &Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

fn stat_of(m: &Metadata) -> FsStat {
    FsStat { dir: m.is_dir(), size: if m.is_dir() { 0 } else { m.len() }, modified_ms: modified_ms(m) }
}

/// Encode file bytes for an inline result, refusing anything over the §5.2 inline payload rule
/// (`EQUOTA`, nothing partial).
pub fn encode_inline(bytes: &[u8], enc: Encoding) -> RpcResult<String> {
    let s = match enc {
        Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        Encoding::Base64 => base64::engine::general_purpose::STANDARD.encode(bytes),
    };
    let encoded = match enc {
        // The JSON-escaped length without the quotes.
        Encoding::Utf8 => bathys_proto::strict::js_json_len(&Value::String(s.clone())) - 2,
        Encoding::Base64 => s.len(),
    };
    if encoded > MAX_INLINE_PAYLOAD_BYTES {
        return Err(rpc_err(ErrorCode::Equota, "the result would be over the 768 KiB inline limit; read less"));
    }
    Ok(s)
}

/// Options of a confined read.
#[derive(Debug, Clone, Copy)]
pub struct ReadRule {
    /// Files larger than this are refused (`EQUOTA`), whatever `max_bytes` says.
    pub file_cap: Option<u64>,
    /// Only files whose mode grants others read (`fs.system.*`; else `EPERM`).
    pub world_readable: bool,
}

/// A checked file: an `O_PATH` handle's metadata, then the file opened for reading.
fn open_regular_for_read(root: &OwnedFd, rel: &str, rule: ReadRule, what: &str) -> RpcResult<(File, Metadata)> {
    let (_, m) = meta(open_below(root, rel, OFlags::PATH, what)?)?;
    check_mode(&m, rule, what)?;
    if !m.is_file() {
        return Err(rpc_err(ErrorCode::Einval, format!("{what} is not a regular file")));
    }
    if let Some(cap) = rule.file_cap {
        if m.len() > cap {
            return Err(rpc_err(ErrorCode::Equota, format!("{what} is larger than {} KiB", cap / 1024)));
        }
    }
    let (f, m2) = meta(open_below(root, rel, OFlags::RDONLY | OFlags::NONBLOCK, what)?)?;
    if m2.dev() != m.dev() || m2.ino() != m.ino() || !m2.is_file() {
        return Err(rpc_err(ErrorCode::Ebusy, format!("{what} changed while it was opened")));
    }
    Ok((f, m2))
}

fn check_mode(m: &Metadata, rule: ReadRule, what: &str) -> RpcResult<()> {
    if rule.world_readable && m.permissions().mode() & 0o004 == 0 {
        return Err(rpc_err(ErrorCode::Eperm, format!("{what} is not readable by every user")));
    }
    Ok(())
}

/// Read `len` bytes at `off` (fewer at the end of the file).
fn read_range(f: &File, off: u64, len: u64) -> RpcResult<Vec<u8>> {
    let mut buf = vec![0u8; usize::try_from(len).map_err(|_| internal("read too large"))?];
    let mut done = 0usize;
    while done < buf.len() {
        match f.read_at(&mut buf[done..], off + done as u64) {
            Ok(0) => break,
            Ok(n) => done += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(internal(format!("read failed: {e}"))),
        }
    }
    buf.truncate(done);
    Ok(buf)
}

/// `stat` of `rel` below `root` (files and directories).
pub fn stat(root: &Path, rel: &str, rule: ReadRule, root_what: &str, what: &str) -> RpcResult<FsStat> {
    let r = open_root(root, root_what)?;
    let (_, m) = meta(open_below(&r, rel, OFlags::PATH, what)?)?;
    check_mode(&m, rule, what)?;
    Ok(stat_of(&m))
}

/// `fs.home.read` / `fs.system.read`: the first min(size, `max_bytes`) bytes of a regular file.
pub fn read_head(
    root: &Path,
    rel: &str,
    max_bytes: Option<u64>,
    enc: Encoding,
    rule: ReadRule,
    root_what: &str,
    what: &str,
) -> RpcResult<String> {
    let r = open_root(root, root_what)?;
    let (f, m) = open_regular_for_read(&r, rel, rule, what)?;
    let n = max_bytes.map_or(m.len(), |x| x.min(m.len()));
    let bytes = read_range(&f, 0, n)?;
    encode_inline(&bytes, enc)
}

/// `steam.gamefiles.stat`.
pub fn gamefiles_stat(root: &Path, rel: &str, prefix: bool) -> RpcResult<FsStat> {
    deny_prefix(rel, prefix)?;
    stat(root, rel, ReadRule { file_cap: None, world_readable: false }, "the game folder", "the file")
}

fn deny_prefix(rel: &str, prefix: bool) -> RpcResult<()> {
    if prefix && gamefiles_prefix_denied(rel) {
        return Err(rpc_err(ErrorCode::Eperm, "the prefix's drive_c/users/ and registry files are never readable"));
    }
    Ok(())
}

/// What `steam.gamefiles.read` reads.
#[derive(Debug, Clone, Copy)]
pub struct RangeRead {
    /// First byte (ignored with `from_end`).
    pub offset: u64,
    /// At most this many bytes (1–262,144).
    pub max_bytes: u64,
    /// Read the last min(size, `max_bytes`) bytes.
    pub from_end: bool,
    /// Result encoding.
    pub encoding: Encoding,
}

/// `steam.gamefiles.read`.
pub fn gamefiles_read(root: &Path, rel: &str, prefix: bool, rr: RangeRead) -> RpcResult<GamefilesData> {
    deny_prefix(rel, prefix)?;
    let r = open_root(root, "the game folder")?;
    let (f, m) = open_regular_for_read(&r, rel, ReadRule { file_cap: None, world_readable: false }, "the file")?;
    let size = m.len();
    let max = rr.max_bytes.min(limits::GAMEFILES_READ_MAX_BYTES);
    let (start, len) = if rr.from_end {
        let len = max.min(size);
        (size - len, len)
    } else if rr.offset >= size {
        (rr.offset, 0)
    } else {
        (rr.offset, max.min(size - rr.offset))
    };
    let bytes = read_range(&f, start, len)?;
    Ok(GamefilesData { data: encode_inline(&bytes, rr.encoding)?, encoding: rr.encoding, offset: start, size })
}

/// `steam.gamefiles.fileVersion`.
pub fn gamefiles_file_version(root: &Path, rel: &str, prefix: bool) -> RpcResult<Option<FileVersion>> {
    deny_prefix(rel, prefix)?;
    let r = open_root(root, "the game folder")?;
    let (f, _) = open_regular_for_read(&r, rel, ReadRule { file_cap: None, world_readable: false }, "the file")?;
    Ok(crate::steam::pe::file_version(&f))
}

/// What `steam.gamefiles.find` looks for.
#[derive(Debug, Clone)]
pub struct FindQuery {
    /// Globs matched against base names.
    pub names: Vec<String>,
    /// Levels below the root (1–10).
    pub depth: u32,
    /// Directory entries visited (1–20,000).
    pub max: u32,
    /// The prefix root (skip `drive_c/users/` and the registry files).
    pub prefix: bool,
    /// Stop after this long (§5.3: 5 s).
    pub time_limit: Duration,
}

/// `steam.gamefiles.find`: regular files whose base name matches a glob, symlinks neither
/// followed nor listed, sorted by path; `truncated` when `max` or the time limit stopped the
/// walk. Directories are reopened from the root by their relative path (so at most two
/// descriptors are open at a time, whatever the tree's shape).
pub fn gamefiles_find(root: &Path, q: &FindQuery) -> RpcResult<FoundFiles> {
    let r = open_root(root, "the game folder")?;
    let deadline = Instant::now() + q.time_limit;
    let mut files = Vec::new();
    let mut visited: u32 = 0;
    let mut truncated = false;
    // (relative path of a directory, level of its entries)
    let mut stack: Vec<(String, u32)> = vec![(String::new(), 1)];
    'walk: while let Some((dir_rel, level)) = stack.pop() {
        let fd = if dir_rel.is_empty() {
            open_below(&r, ".", OFlags::RDONLY | OFlags::DIRECTORY, "the game folder")
        } else {
            open_below(&r, &dir_rel, OFlags::RDONLY | OFlags::DIRECTORY, "a folder")
        };
        let Ok(fd) = fd else { continue };
        let Ok(mut dir) = Dir::new(fd) else { continue };
        while let Some(ent) = dir.read() {
            let Ok(ent) = ent else { break };
            let name_c: &CStr = ent.file_name();
            let name_b = name_c.to_bytes();
            if name_b == b"." || name_b == b".." {
                continue;
            }
            visited += 1;
            if visited > q.max || Instant::now() >= deadline {
                truncated = true;
                break 'walk;
            }
            let Ok(name) = std::str::from_utf8(name_b) else { continue };
            if bathys_proto::rules::has_control(name) {
                continue;
            }
            let rel = if dir_rel.is_empty() { name.to_owned() } else { format!("{dir_rel}/{name}") };
            if q.prefix && gamefiles_prefix_denied(&rel) {
                continue;
            }
            let Ok(dfd) = dir.fd() else { break };
            let ty = match ent.file_type() {
                FileType::Unknown => match rustix::fs::statat(dfd, name_c, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(st) => FileType::from_raw_mode(st.st_mode),
                    Err(_) => continue,
                },
                t => t,
            };
            match ty {
                FileType::Directory if level < q.depth => stack.push((rel, level + 1)),
                FileType::RegularFile if q.names.iter().any(|g| glob_matches(g, name)) => {
                    let Ok(st) = rustix::fs::statat(dfd, name_c, AtFlags::SYMLINK_NOFOLLOW) else { continue };
                    if FileType::from_raw_mode(st.st_mode) == FileType::RegularFile {
                        files.push(FoundFile { path: rel, size: u64::try_from(st.st_size).unwrap_or(0) });
                    }
                }
                _ => {}
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(FoundFiles { files, truncated })
}

/// Read a whole regular file below `root` (≤ `cap` bytes, else `EQUOTA`): artwork sources from
/// the package or the plugin's `files/`.
pub fn read_file_capped(root: &Path, rel: &str, cap: u64, what: &str) -> RpcResult<Vec<u8>> {
    let r = open_root(root, what)?;
    let (f, m) = open_regular_for_read(&r, rel, ReadRule { file_cap: Some(cap), world_readable: false }, what)?;
    read_range(&f, 0, m.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn rule() -> ReadRule {
        ReadRule { file_cap: Some(512 * 1024), world_readable: false }
    }

    #[test]
    fn reads_regular_files_and_refuses_symlinks() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path();
        std::fs::create_dir_all(home.join(".config/app")).unwrap();
        std::fs::write(home.join(".config/app/status"), b"ok\n").unwrap();
        let s = read_head(home, ".config/app/status", None, Encoding::Utf8, rule(), "home", "the file").unwrap();
        assert_eq!(s, "ok\n");
        let s = read_head(home, ".config/app/status", Some(1), Encoding::Base64, rule(), "home", "the file").unwrap();
        assert_eq!(s, "bw==");
        // A symlink as the last component or anywhere on the path is EPERM.
        symlink(home.join(".config/app/status"), home.join(".config/app/link")).unwrap();
        let e = read_head(home, ".config/app/link", None, Encoding::Utf8, rule(), "home", "the file").unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        symlink(home.join(".config/app"), home.join(".config/dirlink")).unwrap();
        let e =
            read_head(home, ".config/dirlink/status", None, Encoding::Utf8, rule(), "home", "the file").unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // `..` cannot escape.
        let e = read_head(&home.join(".config"), "../.config/app/status", None, Encoding::Utf8, rule(), "home", "f")
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // Missing, directory, too large.
        let e = read_head(home, ".config/none", None, Encoding::Utf8, rule(), "home", "f").unwrap_err();
        assert_eq!(e.code, ErrorCode::Enoent);
        let e = read_head(home, ".config/app", None, Encoding::Utf8, rule(), "home", "f").unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        std::fs::write(home.join(".config/app/big"), vec![b'a'; 512 * 1024 + 1]).unwrap();
        let e = read_head(home, ".config/app/big", Some(1), Encoding::Utf8, rule(), "home", "f").unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        // stat works on directories.
        let st = stat(home, ".config/app", rule(), "home", "f").unwrap();
        assert!(st.dir);
        assert_eq!(st.size, 0);
    }

    #[test]
    fn fifo_is_not_opened_for_reading() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("fifo");
        rustix::fs::mknodat(rustix::fs::CWD, &p, FileType::Fifo, Mode::from_raw_mode(0o644), 0).unwrap();
        // Would block forever if opened for reading without a writer.
        let e = read_head(d.path(), "fifo", None, Encoding::Utf8, rule(), "home", "f").unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
    }

    #[test]
    fn world_readable_rule() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("etc/secret");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"x").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o640)).unwrap();
        let w = ReadRule { file_cap: Some(10), world_readable: true };
        let e = read_head(d.path(), "etc/secret", None, Encoding::Utf8, w, "root", "f").unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read_head(d.path(), "etc/secret", None, Encoding::Utf8, w, "root", "f").unwrap(), "x");
    }

    #[test]
    fn inline_rule_counts_escapes() {
        assert!(encode_inline(&vec![1u8; 200 * 1024], Encoding::Utf8).is_err(), "control bytes escape to 6 bytes each");
        assert!(encode_inline(&vec![b'a'; 700 * 1024], Encoding::Utf8).is_ok());
        assert!(encode_inline(&vec![0u8; 600 * 1024], Encoding::Base64).is_err());
        assert_eq!(encode_inline(&[0xFF, b'a'], Encoding::Utf8).unwrap(), "\u{FFFD}a");
    }

    fn game_tree(root: &Path) {
        for (p, data) in [
            ("bin/game.exe", &b"MZ"[..]),
            ("bin/Engine.DLL", b"MZ"),
            ("bin/readme.txt", b"r"),
            ("data/a/b/deep.exe", b"MZ"),
            ("drive_c/users/steamuser/secret.exe", b"MZ"),
            ("drive_c/Program Files/x.exe", b"MZ"),
            ("user.reg", b"r"),
            ("System.reg", b"r"),
        ] {
            let f = root.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, data).unwrap();
        }
        symlink("/etc", root.join("bin/etc-link")).unwrap();
        symlink(root.join("bin/game.exe"), root.join("bin/link.exe")).unwrap();
    }

    #[test]
    fn find_matches_names_skips_symlinks_and_private_prefix_parts() {
        let d = tempfile::tempdir().unwrap();
        game_tree(d.path());
        let q = FindQuery {
            names: vec!["*.exe".into(), "*.dll".into(), "*.reg".into()],
            depth: 10,
            max: 20_000,
            prefix: true,
            time_limit: Duration::from_secs(5),
        };
        let r = gamefiles_find(d.path(), &q).unwrap();
        let paths: Vec<&str> = r.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["bin/Engine.DLL", "bin/game.exe", "data/a/b/deep.exe", "drive_c/Program Files/x.exe"]);
        assert!(!r.truncated);
        // Not a prefix: registry files and users are found.
        let r = gamefiles_find(d.path(), &FindQuery { prefix: false, ..q.clone() }).unwrap();
        assert!(r.files.iter().any(|f| f.path == "user.reg"));
        assert!(r.files.iter().any(|f| f.path == "drive_c/users/steamuser/secret.exe"));
        // Depth 1: root entries only.
        let r = gamefiles_find(d.path(), &FindQuery { depth: 1, ..q.clone() }).unwrap();
        assert!(r.files.is_empty());
        let r = gamefiles_find(d.path(), &FindQuery { depth: 2, ..q.clone() }).unwrap();
        assert_eq!(r.files.len(), 2);
        // max stops the walk.
        let r = gamefiles_find(d.path(), &FindQuery { max: 2, ..q.clone() }).unwrap();
        assert!(r.truncated);
        // A zero time limit truncates at once.
        let r = gamefiles_find(d.path(), &FindQuery { time_limit: Duration::ZERO, ..q }).unwrap();
        assert!(r.truncated);
    }

    #[test]
    fn gamefiles_read_ranges_and_prefix_rules() {
        let d = tempfile::tempdir().unwrap();
        game_tree(d.path());
        std::fs::write(d.path().join("log.txt"), b"0123456789").unwrap();
        let rr = RangeRead { offset: 2, max_bytes: 3, from_end: false, encoding: Encoding::Utf8 };
        let g = gamefiles_read(d.path(), "log.txt", false, rr).unwrap();
        assert_eq!((g.data.as_str(), g.offset, g.size), ("234", 2, 10));
        let g = gamefiles_read(d.path(), "log.txt", false, RangeRead { from_end: true, ..rr }).unwrap();
        assert_eq!((g.data.as_str(), g.offset), ("789", 7));
        let g = gamefiles_read(d.path(), "log.txt", false, RangeRead { offset: 50, ..rr }).unwrap();
        assert_eq!((g.data.as_str(), g.offset), ("", 50));
        let e = gamefiles_read(d.path(), "user.reg", true, rr).unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        let e = gamefiles_read(d.path(), "DRIVE_C/Users/steamuser/secret.exe", true, rr).unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        let e = gamefiles_read(d.path(), "bin/link.exe", false, rr).unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        let e = gamefiles_stat(d.path(), "bin/etc-link/passwd", false).unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        assert!(gamefiles_stat(d.path(), "bin", false).unwrap().dir);
    }

    #[test]
    fn file_version_through_the_confined_open() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("game.exe"), crate::steam::pe::build_test_pe([2, 0, 1, 7], [2, 0, 0, 0])).unwrap();
        std::fs::write(d.path().join("text.txt"), b"hello").unwrap();
        let v = gamefiles_file_version(d.path(), "game.exe", false).unwrap().unwrap();
        assert_eq!(v.file_version, "2.0.1.7");
        assert_eq!(gamefiles_file_version(d.path(), "text.txt", false).unwrap(), None);
    }
}
