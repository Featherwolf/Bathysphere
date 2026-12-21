// SPDX-License-Identifier: GPL-2.0-or-later
//! `fs.read/write/list/delete/stat` (`files.plugin`, §5.3). Owner: M2.
//!
//! Under `data/plugin-data/<id>/files/` only (each directory 0700, owned by hostd's uid, never a
//! symlink), package-path syntax, every open confined beneath `files/` ([`super::confine`]: no
//! symlink is ever followed); atomic writes (temp file in the same directory, fsync, rename,
//! directory fsync) and `append`; the 50 MiB quota covers every regular file including
//! `net.fetch` `saveTo` files, checked under a per-plugin lock so concurrent writes cannot
//! overshoot it; the §5.2 inline payload rule (768 KiB encoded) for reads.
//!
//! Temp files are named `.bathys-tmp-<hex>`: hidden names are not package paths, so a plugin
//! can neither address nor list them, and they do not count towards the quota while a
//! `saveTo` download is still running.
//!
//! The quota walk visits at most [`MAX_ENTRIES`] directory entries, and a write that would
//! make the tree hold more (its new parent directories and the file counted) is refused with
//! `EQUOTA` before anything is created (the spec has no entry-count limit; this bounds the disk
//! the byte quota does not count, directories, and the cost of the walk every write makes).

use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;

use base64::Engine as _;
use rustix::fs::{AtFlags, Mode, OFlags};
use serde_json::Value;

use bathys_proto::rpc::broker::{
    self as b, limits::FILES_QUOTA_BYTES, methods, BrokerMethod, Encoding, FsEntry, FsStat,
};
use bathys_proto::rpc::MAX_INLINE_PAYLOAD_BYTES;

use super::confine::{self, kind, map_io, Kind, Op};
use super::{blocking, lock, Shared};
use crate::types::{internal, rpc_err, CallCtx, ErrorCode, PluginId, RpcResult};
use crate::util;

/// Directory entries `files/` may hold (and the quota walk visits at most): 16,384 directories
/// are 64 MiB on a 4 KiB-block file system, and one walk stays a few milliseconds.
pub const MAX_ENTRIES: usize = 16_384;

/// Deepest directory nesting a package path allows (256 chars, one-char segments).
const MAX_DEPTH: usize = 129;

/// Serve one of this file's methods; `p` is already normalized and authorized.
pub(super) async fn handle(sh: &Arc<Shared>, call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    let sh = sh.clone();
    let id = call.plugin.id.clone();
    match method {
        methods::FsRead::NAME => {
            let p = b::parse_params::<methods::FsRead>(&p)?;
            let enc = p.encoding.unwrap_or_default();
            let s = blocking(move || read(&sh, &id, &p.path, p.offset.unwrap_or(0), p.length, enc)).await?;
            b::result_value::<methods::FsRead>(&s)
        }
        methods::FsWrite::NAME => {
            let p = b::parse_params::<methods::FsWrite>(&p)?;
            let bytes = decode(&p.data, p.encoding.unwrap_or_default())?;
            blocking(move || write(&sh, &id, &p.path, &bytes, p.append.unwrap_or(false))).await?;
            b::result_value::<methods::FsWrite>(&b::Empty {})
        }
        methods::FsList::NAME => {
            let p = b::parse_params::<methods::FsList>(&p)?;
            let entries = blocking(move || list(&sh, &id, p.path.as_deref())).await?;
            b::result_value::<methods::FsList>(&entries)
        }
        methods::FsDelete::NAME => {
            let p = b::parse_params::<methods::FsDelete>(&p)?;
            blocking(move || delete(&sh, &id, &p.path)).await?;
            b::result_value::<methods::FsDelete>(&b::Empty {})
        }
        methods::FsStat::NAME => {
            let p = b::parse_params::<methods::FsStat>(&p)?;
            let st = blocking(move || stat(&sh, &id, &p.path)).await?;
            b::result_value::<methods::FsStat>(&st)
        }
        other => Err(rpc_err(ErrorCode::Einval, format!("unknown method `{other}`"))),
    }
}

/// Decode a `data`/`body` param in `enc` (already checked to be valid by the params).
pub(crate) fn decode(data: &str, enc: Encoding) -> RpcResult<Vec<u8>> {
    match enc {
        Encoding::Utf8 => Ok(data.as_bytes().to_vec()),
        Encoding::Base64 if data.is_empty() => Ok(Vec::new()),
        Encoding::Base64 => base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|_| rpc_err(ErrorCode::Einval, "data is not padded standard base64")),
    }
}

/// Encode bytes for a result in `enc` (`utf8`: invalid sequences become U+FFFD) and apply the
/// §5.2 inline payload rule to the encoded form (as JSON-escaped text).
pub(crate) fn encode_inline(bytes: &[u8], enc: Encoding) -> RpcResult<String> {
    let s = match enc {
        Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
        Encoding::Base64 => base64::engine::general_purpose::STANDARD.encode(bytes),
    };
    if inline_size(&s) > MAX_INLINE_PAYLOAD_BYTES {
        return Err(rpc_err(ErrorCode::Equota, "the result would be over the 768 KiB inline limit; read it in ranges"));
    }
    Ok(s)
}

/// Bytes of `s` as the body of a JSON string (quotes excluded), as the runtime line carries it.
pub(crate) fn inline_size(s: &str) -> usize {
    s.bytes()
        .map(|b| match b {
            b'"' | b'\\' | 0x08 | 0x0c | b'\n' | b'\r' | b'\t' => 2,
            0..=0x1f => 6,
            _ => 1,
        })
        .sum()
}

/// Open (creating 0700 as needed) the plugin's `files/` directory.
pub(crate) fn files_root(sh: &Shared, id: &PluginId) -> RpcResult<OwnedFd> {
    let p = sh.ctx.paths();
    let uid = sh.ctx.uid();
    let files = p.plugin_files_dir(id);
    for dir in [p.plugin_data_root(), p.plugin_data_dir(id), files.clone()] {
        util::fs::ensure_private_dir(&dir, uid).map_err(|e| {
            tracing::warn!(dir = %dir.display(), error = %e, "plugin data directory refused");
            internal("the plugin's data directory cannot be used")
        })?;
    }
    confine::open_dir(&files).map_err(|e| {
        tracing::warn!(dir = %files.display(), error = %e, "plugin files directory refused");
        internal("the plugin's files directory cannot be used")
    })
}

fn read(sh: &Shared, id: &PluginId, path: &str, offset: u64, length: Option<u64>, enc: Encoding) -> RpcResult<String> {
    let root = files_root(sh, id)?;
    let fd = confine::open_beneath(root.as_fd(), path, OFlags::RDONLY | OFlags::NONBLOCK, Mode::empty())
        .map_err(|e| map_io(e, Op::Read))?;
    let st = rustix::fs::fstat(&fd).map_err(|e| map_io(e.into(), Op::Read))?;
    let size = match kind(&st) {
        Kind::File(n) => n,
        Kind::Dir => return Err(rpc_err(ErrorCode::Einval, "the path is a directory")),
        _ => return Err(rpc_err(ErrorCode::Einval, "the path is not a regular file")),
    };
    if offset >= size {
        return Ok(String::new());
    }
    let len = length.unwrap_or(u64::MAX).min(size - offset);
    // Encoded text is never shorter than the raw bytes (escapes, base64, U+FFFD).
    if len > MAX_INLINE_PAYLOAD_BYTES as u64 {
        return Err(rpc_err(ErrorCode::Equota, "the result would be over the 768 KiB inline limit; read it in ranges"));
    }
    let bytes = read_range(&File::from(fd), offset, len as usize).map_err(|e| map_io(e, Op::Read))?;
    encode_inline(&bytes, enc)
}

/// Read up to `len` bytes at `offset` (less if the file ends first).
pub(crate) fn read_range(f: &File, offset: u64, len: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0u8; len];
    let mut got = 0;
    while got < len {
        match f.read_at(&mut buf[got..], offset + got as u64) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    buf.truncate(got);
    Ok(buf)
}

fn write(sh: &Shared, id: &PluginId, path: &str, bytes: &[u8], append: bool) -> RpcResult<()> {
    let l = sh.files_locks.get(id);
    let _g = lock(&l);
    let root = files_root(sh, id)?;
    // Quota and entry checks come before anything is created: a refused write leaves files/
    // as it was (missing parent directories included).
    let tree = check_room(root.as_fd(), path, sh.files_saving.get(id).live.load(Ordering::SeqCst) == 0)?;
    let (parent, name) = confine::parent_of(root.as_fd(), path, true).map_err(|e| map_io(e, Op::Write))?;
    let existing = match confine::stat_at(parent.as_fd(), &name).map_err(|e| map_io(e, Op::Write))? {
        None => 0,
        Some(st) => match kind(&st) {
            Kind::File(n) => n,
            Kind::Dir => return Err(rpc_err(ErrorCode::Einval, "the path is a directory")),
            Kind::Symlink => return Err(rpc_err(ErrorCode::Eperm, "the path is a symlink (never followed)")),
            Kind::Other => return Err(rpc_err(ErrorCode::Einval, "the path is not a regular file")),
        },
    };
    let used = tree.bytes;
    let new = bytes.len() as u64;
    let after = if append { used.saturating_add(new) } else { used.saturating_sub(existing).saturating_add(new) };
    if after > FILES_QUOTA_BYTES {
        return Err(rpc_err(ErrorCode::Equota, "files/ is at most 50 MiB per plugin; nothing was written"));
    }
    if append {
        let flags =
            OFlags::WRONLY | OFlags::APPEND | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
        let fd = rustix::fs::openat(parent.as_fd(), name.as_str(), flags, Mode::from_raw_mode(0o600))
            .map_err(|e| map_io(e.into(), Op::Write))?;
        let mut f = File::from(fd);
        f.write_all(bytes).and_then(|()| f.sync_data()).map_err(|e| map_io(e, Op::Write))
    } else {
        replace_atomic(parent.as_fd(), &name, bytes).map_err(|e| map_io(e, Op::Write))
    }
}

/// A fresh hidden temp name in a plugin directory.
const TEMP_PREFIX: &str = ".bathys-tmp-";

fn temp_name() -> std::io::Result<String> {
    Ok(format!("{TEMP_PREFIX}{}", util::random::try_hex(8)?))
}

/// Create a temp file in `dir` (0600, exclusive, never through a symlink).
fn create_temp(dir: BorrowedFd<'_>) -> std::io::Result<(String, File)> {
    let name = temp_name()?;
    let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let fd = rustix::fs::openat(dir, name.as_str(), flags, Mode::from_raw_mode(0o600))?;
    Ok((name, File::from(fd)))
}

/// Write `name` in `dir` atomically: temp file, write, fsync, rename over the target, fsync the
/// directory. On error the target is unchanged and the temp file is gone.
fn replace_atomic(dir: BorrowedFd<'_>, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let (tmp, mut f) = create_temp(dir)?;
    let r = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        rustix::fs::renameat(dir, tmp.as_str(), dir, name)?;
        rustix::fs::fsync(dir)?;
        Ok(())
    })();
    if r.is_err() {
        let _ = rustix::fs::unlinkat(dir, tmp.as_str(), AtFlags::empty());
    }
    r
}

/// Total bytes of the regular files under `root` (temp files excluded).
pub(crate) fn usage(root: BorrowedFd<'_>) -> RpcResult<u64> {
    Ok(tree_usage(root, false)?.bytes)
}

/// What `files/` holds: regular-file bytes (the quota) and directory entries (the entry limit).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TreeUsage {
    /// Bytes of regular files.
    pub bytes: u64,
    /// Entries visited (files, directories and anything else with a package-path name).
    pub entries: usize,
}

/// Walk `files/` once ([`MAX_ENTRIES`] at most, else `EQUOTA`). With `sweep` (under the files
/// lock, no `saveTo` download in flight), temp files a stopped host left behind are removed.
pub(crate) fn tree_usage(root: BorrowedFd<'_>, sweep: bool) -> RpcResult<TreeUsage> {
    let mut total = 0u64;
    let mut visited = 0usize;
    walk(root, 0, sweep, &mut total, &mut visited)?;
    Ok(TreeUsage { bytes: total, entries: visited })
}

/// Before a write to `rel` creates anything: the tree's usage, refusing (`EQUOTA`) when the
/// directories and the file the write would create take `files/` past [`MAX_ENTRIES`].
pub(crate) fn check_room(root: BorrowedFd<'_>, rel: &str, sweep: bool) -> RpcResult<TreeUsage> {
    let tree = tree_usage(root, sweep)?;
    let missing = confine::missing_parents(root, rel).map_err(|e| map_io(e, Op::Write))?;
    // The file itself may be new too.
    if tree.entries.saturating_add(missing).saturating_add(1) > MAX_ENTRIES {
        return Err(rpc_err(ErrorCode::Equota, "files/ holds too many entries; delete some first"));
    }
    Ok(tree)
}

fn walk(dir: BorrowedFd<'_>, depth: usize, sweep: bool, total: &mut u64, visited: &mut usize) -> RpcResult<()> {
    if depth > MAX_DEPTH {
        return Err(rpc_err(ErrorCode::Equota, "files/ is nested too deeply"));
    }
    let entries = rustix::fs::Dir::read_from(dir).map_err(|e| map_io(e.into(), Op::Read))?;
    for ent in entries {
        let ent = ent.map_err(|e| map_io(e.into(), Op::Read))?;
        let Ok(name) = ent.file_name().to_str() else { continue };
        if !bathys_proto::rules::is_package_path(name) {
            if sweep && name.starts_with(TEMP_PREFIX) {
                let _ = rustix::fs::unlinkat(dir, name, AtFlags::empty());
            }
            continue;
        }
        *visited += 1;
        if *visited > MAX_ENTRIES {
            return Err(rpc_err(ErrorCode::Equota, "files/ holds too many entries to check its quota"));
        }
        let Some(st) = confine::stat_at(dir, name).map_err(|e| map_io(e, Op::Read))? else { continue };
        match kind(&st) {
            Kind::File(n) => *total = total.saturating_add(n),
            Kind::Dir => {
                let sub = rustix::fs::openat(dir, name, confine::dir_flags(), Mode::empty())
                    .map_err(|e| map_io(e.into(), Op::Read))?;
                walk(sub.as_fd(), depth + 1, sweep, total, visited)?;
            }
            Kind::Symlink | Kind::Other => {}
        }
    }
    Ok(())
}

fn list(sh: &Shared, id: &PluginId, path: Option<&str>) -> RpcResult<Vec<FsEntry>> {
    let root = files_root(sh, id)?;
    let dir = match path {
        None => root,
        Some(p) => {
            let fd = confine::open_beneath(root.as_fd(), p, OFlags::RDONLY | OFlags::NONBLOCK, Mode::empty())
                .map_err(|e| map_io(e, Op::Read))?;
            let st = rustix::fs::fstat(&fd).map_err(|e| map_io(e.into(), Op::Read))?;
            if kind(&st) != Kind::Dir {
                return Err(rpc_err(ErrorCode::Einval, "the path is not a directory"));
            }
            fd
        }
    };
    let mut out = Vec::new();
    let mut bytes = 2usize;
    for ent in rustix::fs::Dir::read_from(&dir).map_err(|e| map_io(e.into(), Op::Read))? {
        let ent = ent.map_err(|e| map_io(e.into(), Op::Read))?;
        let Ok(name) = ent.file_name().to_str() else { continue };
        if !bathys_proto::rules::is_package_path(name) {
            continue;
        }
        let Some(st) = confine::stat_at(dir.as_fd(), name).map_err(|e| map_io(e, Op::Read))? else { continue };
        let entry = match kind(&st) {
            Kind::File(n) => FsEntry { name: name.to_owned(), dir: false, size: n },
            Kind::Dir => FsEntry { name: name.to_owned(), dir: true, size: 0 },
            Kind::Symlink | Kind::Other => continue,
        };
        bytes += name.len() + 48;
        if bytes > MAX_INLINE_PAYLOAD_BYTES {
            return Err(rpc_err(ErrorCode::Equota, "the directory has too many entries to list inline"));
        }
        out.push(entry);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn delete(sh: &Shared, id: &PluginId, path: &str) -> RpcResult<()> {
    let l = sh.files_locks.get(id);
    let _g = lock(&l);
    let root = files_root(sh, id)?;
    let (parent, name) = confine::parent_of(root.as_fd(), path, false).map_err(|e| map_io(e, Op::Read))?;
    let st = confine::stat_at(parent.as_fd(), &name)
        .map_err(|e| map_io(e, Op::Read))?
        .ok_or_else(|| rpc_err(ErrorCode::Enoent, "no such file or directory"))?;
    let flags = match kind(&st) {
        Kind::File(_) => AtFlags::empty(),
        Kind::Dir => AtFlags::REMOVEDIR,
        Kind::Symlink => return Err(rpc_err(ErrorCode::Eperm, "the path is a symlink (never followed)")),
        Kind::Other => return Err(rpc_err(ErrorCode::Einval, "the path is not a regular file")),
    };
    match rustix::fs::unlinkat(parent.as_fd(), name.as_str(), flags) {
        Ok(()) => rustix::fs::fsync(parent.as_fd()).map_err(|e| map_io(e.into(), Op::Write)),
        Err(rustix::io::Errno::NOTEMPTY | rustix::io::Errno::EXIST) => {
            Err(rpc_err(ErrorCode::Einval, "the directory is not empty"))
        }
        Err(e) => Err(map_io(e.into(), Op::Write)),
    }
}

fn stat(sh: &Shared, id: &PluginId, path: &str) -> RpcResult<FsStat> {
    let root = files_root(sh, id)?;
    let (parent, name) = confine::parent_of(root.as_fd(), path, false).map_err(|e| map_io(e, Op::Read))?;
    let st = confine::stat_at(parent.as_fd(), &name)
        .map_err(|e| map_io(e, Op::Read))?
        .ok_or_else(|| rpc_err(ErrorCode::Enoent, "no such file or directory"))?;
    let modified_ms = confine::mtime_ms(&st);
    match kind(&st) {
        Kind::File(size) => Ok(FsStat { dir: false, size, modified_ms }),
        Kind::Dir => Ok(FsStat { dir: true, size: 0, modified_ms }),
        Kind::Symlink => Err(rpc_err(ErrorCode::Eperm, "the path is a symlink (never followed)")),
        Kind::Other => Err(rpc_err(ErrorCode::Einval, "the path is not a regular file")),
    }
}

/// A plugin's `saveTo` downloads in flight: how many, and the bytes their temp files hold.
#[derive(Debug, Default)]
pub(crate) struct Saving {
    live: AtomicUsize,
    bytes: AtomicU64,
}

/// A `net.fetch` `saveTo` target being written: a temp file next to the target that becomes
/// the target only on [`SaveFile::commit`]; dropped uncommitted, the temp file is removed.
/// While they stream, a plugin's downloads together stay within the room its quota had left.
#[derive(Debug)]
pub(crate) struct SaveFile {
    parent: OwnedFd,
    name: String,
    tmp: String,
    file: Option<File>,
    written: u64,
    committed: bool,
    saving: Arc<Saving>,
    room: u64,
}

impl SaveFile {
    /// Create missing parents of `rel` under the plugin's `files/`, refuse a directory, symlink
    /// or special file at `rel`, and open the temp file.
    pub(crate) fn prepare(sh: &Shared, id: &PluginId, rel: &str) -> RpcResult<SaveFile> {
        let root = files_root(sh, id)?;
        // The same entry limit as fs.write, checked under the files lock before a directory is
        // made (the byte quota is checked again when the download commits).
        let l = sh.files_locks.get(id);
        let _g = lock(&l);
        let saving = sh.files_saving.get(id);
        let tree = check_room(root.as_fd(), rel, saving.live.load(Ordering::SeqCst) == 0)?;
        let (parent, name) = confine::parent_of(root.as_fd(), rel, true).map_err(|e| map_io(e, Op::Write))?;
        let existing = check_target(parent.as_fd(), &name)?;
        let (tmp, file) = create_temp(parent.as_fd()).map_err(|e| map_io(e, Op::Write))?;
        saving.live.fetch_add(1, Ordering::SeqCst);
        let room = FILES_QUOTA_BYTES.saturating_sub(tree.bytes.saturating_sub(existing));
        Ok(SaveFile { parent, name, tmp, file: Some(file), written: 0, committed: false, saving, room })
    }

    /// Append body bytes.
    pub(crate) fn write(&mut self, chunk: &[u8]) -> RpcResult<()> {
        let f = self.file.as_mut().ok_or_else(|| internal("the saveTo file is closed"))?;
        let n = chunk.len() as u64;
        if self.saving.bytes.fetch_add(n, Ordering::SeqCst) + n > self.room {
            self.saving.bytes.fetch_sub(n, Ordering::SeqCst);
            return Err(rpc_err(ErrorCode::Equota, "files/ is at most 50 MiB per plugin; nothing was saved"));
        }
        self.written += n;
        f.write_all(chunk).map_err(|e| map_io(e, Op::Write))
    }

    /// Make the temp file the target, if the plugin's quota allows it (`EQUOTA`, nothing saved).
    /// Returns the size saved.
    pub(crate) fn commit(mut self, sh: &Shared, id: &PluginId) -> RpcResult<u64> {
        let l = sh.files_locks.get(id);
        let _g = lock(&l);
        if let Some(f) = self.file.take() {
            f.sync_all().map_err(|e| map_io(e, Op::Write))?;
        }
        let existing = check_target(self.parent.as_fd(), &self.name)?;
        let root = files_root(sh, id)?;
        let used = usage(root.as_fd())?;
        if used.saturating_sub(existing).saturating_add(self.written) > FILES_QUOTA_BYTES {
            return Err(rpc_err(ErrorCode::Equota, "files/ is at most 50 MiB per plugin; nothing was saved"));
        }
        rustix::fs::renameat(self.parent.as_fd(), self.tmp.as_str(), self.parent.as_fd(), self.name.as_str())
            .map_err(|e| map_io(e.into(), Op::Write))?;
        self.committed = true;
        rustix::fs::fsync(self.parent.as_fd()).map_err(|e| map_io(e.into(), Op::Write))?;
        Ok(self.written)
    }
}

/// The size of the regular file at `name` (0 when absent); a directory is `EINVAL`, a symlink
/// `EPERM`.
fn check_target(dir: BorrowedFd<'_>, name: &str) -> RpcResult<u64> {
    match confine::stat_at(dir, name).map_err(|e| map_io(e, Op::Write))? {
        None => Ok(0),
        Some(st) => match kind(&st) {
            Kind::File(n) => Ok(n),
            Kind::Dir => Err(rpc_err(ErrorCode::Einval, "saveTo is a directory")),
            Kind::Symlink => Err(rpc_err(ErrorCode::Eperm, "saveTo is a symlink (never followed)")),
            Kind::Other => Err(rpc_err(ErrorCode::Einval, "saveTo is not a regular file")),
        },
    }
}

impl Drop for SaveFile {
    fn drop(&mut self) {
        if !self.committed {
            self.file.take();
            let _ = rustix::fs::unlinkat(self.parent.as_fd(), self.tmp.as_str(), AtFlags::empty());
        }
        self.saving.bytes.fetch_sub(self.written, Ordering::SeqCst);
        self.saving.live.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::test_support::{call, Env};
    use crate::types::Permission;
    use serde_json::json;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.fs.test","name":"F","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["files.plugin"]}"#;

    #[tokio::test]
    async fn write_read_list_stat_delete_round_trip() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::FilesPlugin]);
        call(&env, &c, "fs.write", json!({"path": "notes/a.txt", "data": "héllo"})).await.unwrap();
        call(&env, &c, "fs.write", json!({"path": "notes/a.txt", "data": " world", "append": true})).await.unwrap();
        assert_eq!(call(&env, &c, "fs.read", json!({"path": "notes/a.txt"})).await.unwrap(), json!("héllo world"));
        assert_eq!(
            call(&env, &c, "fs.read", json!({"path": "notes/a.txt", "offset": 7, "length": 3})).await.unwrap(),
            json!("wor")
        );
        assert_eq!(call(&env, &c, "fs.read", json!({"path": "notes/a.txt", "offset": 100})).await.unwrap(), json!(""));
        assert_eq!(
            call(&env, &c, "fs.read", json!({"path": "notes/a.txt", "length": 2, "encoding": "base64"})).await.unwrap(),
            json!("aMM=")
        );
        call(&env, &c, "fs.write", json!({"path": "b.bin", "data": "/w==", "encoding": "base64"})).await.unwrap();
        assert_eq!(call(&env, &c, "fs.read", json!({"path": "b.bin"})).await.unwrap(), json!("\u{fffd}"));
        let list = call(&env, &c, "fs.list", json!({})).await.unwrap();
        assert_eq!(
            list,
            json!([{"name": "b.bin", "dir": false, "size": 1}, {"name": "notes", "dir": true, "size": 0}])
        );
        let st = call(&env, &c, "fs.stat", json!({"path": "notes/a.txt"})).await.unwrap();
        assert_eq!(st["size"], json!(12));
        assert_eq!(st["dir"], json!(false));
        assert!(st["modifiedMs"].as_u64().unwrap() > 1_600_000_000_000);
        let e = call(&env, &c, "fs.delete", json!({"path": "notes"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "not empty");
        call(&env, &c, "fs.delete", json!({"path": "notes/a.txt"})).await.unwrap();
        call(&env, &c, "fs.delete", json!({"path": "notes"})).await.unwrap();
        let e = call(&env, &c, "fs.stat", json!({"path": "notes"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enoent);
        let e = call(&env, &c, "fs.list", json!({"path": "nope"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enoent);
        let e = call(&env, &c, "fs.read", json!({"path": "b.bin/x"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enoent);
        let e = call(&env, &c, "fs.write", json!({"path": "b.bin/x", "data": ""})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "a parent is a file");
        // No temp files are left behind and the files are private.
        let files = env.ctx.paths().plugin_files_dir(&c.plugin.id);
        let names: Vec<_> = std::fs::read_dir(&files).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 1, "{names:?}");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(files.join("b.bin")).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::metadata(&files).unwrap().permissions().mode() & 0o777, 0o700);
    }

    #[tokio::test]
    async fn directories_are_not_files() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::FilesPlugin]);
        call(&env, &c, "fs.write", json!({"path": "d/f", "data": "x"})).await.unwrap();
        for (m, p) in [("fs.read", json!({"path": "d"})), ("fs.write", json!({"path": "d", "data": "x"}))] {
            let e = call(&env, &c, m, p).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Einval, "{m}");
        }
        let e = call(&env, &c, "fs.list", json!({"path": "d/f"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
        let e = call(&env, &c, "fs.delete", json!({"path": "missing"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enoent);
    }

    #[tokio::test]
    async fn path_traversal_is_refused_before_any_file_is_touched() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::FilesPlugin]);
        for path in
            ["../x", "/etc/passwd", "a/../../x", ".hidden", "a//b", "a/./b", "..", "a\\b", "~/x", "a/.bathys-tmp-1"]
        {
            for (m, p) in [
                ("fs.read", json!({"path": path})),
                ("fs.write", json!({"path": path, "data": "x"})),
                ("fs.stat", json!({"path": path})),
                ("fs.delete", json!({"path": path})),
                ("fs.list", json!({"path": path})),
            ] {
                let e = call(&env, &c, m, p).await.unwrap_err();
                assert_eq!(e.code, ErrorCode::Einval, "{m} {path}");
            }
        }
        assert!(!env.root().join("x").exists());
    }

    #[tokio::test]
    async fn planted_symlinks_are_never_followed() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::FilesPlugin]);
        call(&env, &c, "fs.write", json!({"path": "keep", "data": "x"})).await.unwrap();
        let files = env.ctx.paths().plugin_files_dir(&c.plugin.id);
        let outside = env.root().join("outside");
        std::fs::create_dir(&outside).unwrap();
        std::fs::write(outside.join("secret"), b"top secret").unwrap();
        std::os::unix::fs::symlink(&outside, files.join("dir")).unwrap();
        std::os::unix::fs::symlink(outside.join("secret"), files.join("link")).unwrap();
        for (m, p) in [
            ("fs.read", json!({"path": "dir/secret"})),
            ("fs.read", json!({"path": "link"})),
            ("fs.write", json!({"path": "dir/secret", "data": "pwned"})),
            ("fs.write", json!({"path": "link", "data": "pwned"})),
            ("fs.write", json!({"path": "link", "data": "pwned", "append": true})),
            ("fs.stat", json!({"path": "link"})),
            ("fs.list", json!({"path": "dir"})),
            ("fs.delete", json!({"path": "dir/secret"})),
        ] {
            let e = call(&env, &c, m, p.clone()).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Eperm, "{m} {p}");
        }
        assert_eq!(std::fs::read(outside.join("secret")).unwrap(), b"top secret");
        // Symlinks are not listed.
        let list = call(&env, &c, "fs.list", json!({})).await.unwrap();
        assert_eq!(list, json!([{"name": "keep", "dir": false, "size": 1}]));
        // A symlinked files/ directory itself is refused.
        std::fs::remove_dir_all(&files).unwrap();
        std::os::unix::fs::symlink(&outside, &files).unwrap();
        let e = call(&env, &c, "fs.read", json!({"path": "secret"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einternal);
    }

    #[tokio::test]
    async fn quota_counts_every_file_and_writes_nothing_when_exceeded() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::FilesPlugin]);
        let files = env.ctx.paths().plugin_files_dir(&c.plugin.id);
        call(&env, &c, "fs.write", json!({"path": "seed", "data": ""})).await.unwrap();
        // 49.5 MiB already used (sparse files written directly; the quota counts their size).
        let f = std::fs::File::create(files.join("big")).unwrap();
        f.set_len(49 * 1024 * 1024).unwrap();
        std::fs::create_dir(files.join("sub")).unwrap();
        let f = std::fs::File::create(files.join("sub/more")).unwrap();
        f.set_len(512 * 1024).unwrap();
        let half = "a".repeat(512 * 1024);
        call(&env, &c, "fs.write", json!({"path": "x", "data": half})).await.unwrap();
        let e = call(&env, &c, "fs.write", json!({"path": "y", "data": "z"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        assert!(!files.join("y").exists(), "nothing written");
        let e = call(&env, &c, "fs.write", json!({"path": "x", "data": "z", "append": true})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        // Replacing a file counts only the difference.
        call(&env, &c, "fs.write", json!({"path": "x", "data": "small"})).await.unwrap();
        call(&env, &c, "fs.delete", json!({"path": "big"})).await.unwrap();
        call(&env, &c, "fs.write", json!({"path": "y", "data": "z"})).await.unwrap();
    }

    #[tokio::test]
    async fn downloads_in_flight_share_the_quota_and_leftover_temp_files_go() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::FilesPlugin]);
        let sh = Shared::new(env.ctx.clone(), crate::broker::BrokerConfig::fake(env.ctx.paths()));
        let (id, files) = (&c.plugin.id, env.ctx.paths().plugin_files_dir(&c.plugin.id));
        call(&env, &c, "fs.write", json!({"path": "seed", "data": ""})).await.unwrap();
        std::fs::write(files.join(".bathys-tmp-0123456789abcdef"), b"left by a host that stopped").unwrap();
        std::fs::File::create(files.join("big")).unwrap().set_len(49 * 1024 * 1024).unwrap();
        let mut a = SaveFile::prepare(&sh, id, "a").unwrap();
        assert!(!files.join(".bathys-tmp-0123456789abcdef").exists(), "swept with no download in flight");
        let mut b = SaveFile::prepare(&sh, id, "b").unwrap();
        write(&sh, id, "w", b"x", false).unwrap();
        assert!(files.join(&a.tmp).exists() && files.join(&b.tmp).exists(), "no sweep while downloads are in flight");
        let part = vec![0u8; 600 * 1024];
        a.write(&part).unwrap();
        // Each fits the 1 MiB left on its own; together they do not, so the second stops while streaming.
        assert_eq!(b.write(&part).unwrap_err().code, ErrorCode::Equota);
        assert_eq!(sh.files_saving.get(id).bytes.load(Ordering::SeqCst), 600 * 1024, "a refused chunk is not counted");
        drop((a, b));
        let mut d = SaveFile::prepare(&sh, id, "d").unwrap();
        d.write(&part).unwrap();
        assert_eq!(d.commit(&sh, id).unwrap(), 600 * 1024);
        let names: Vec<_> = std::fs::read_dir(&files).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names.len(), 4, "seed, big, w and d: no temp file is left: {names:?}");
    }

    #[tokio::test]
    async fn reads_obey_the_inline_rule() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::FilesPlugin]);
        let files = env.ctx.paths().plugin_files_dir(&c.plugin.id);
        call(&env, &c, "fs.write", json!({"path": "seed", "data": ""})).await.unwrap();
        std::fs::write(files.join("big"), vec![b'a'; 800 * 1024]).unwrap();
        let e = call(&env, &c, "fs.read", json!({"path": "big"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        // 600 KiB raw is 800 KiB as base64.
        let e = call(&env, &c, "fs.read", json!({"path": "big", "length": 600 * 1024, "encoding": "base64"}))
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        // Escaping counts: 500 KiB of quotes is 1000 KiB escaped.
        std::fs::write(files.join("quotes"), vec![b'"'; 500 * 1024]).unwrap();
        let e = call(&env, &c, "fs.read", json!({"path": "quotes"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        let ok = call(&env, &c, "fs.read", json!({"path": "big", "offset": 100, "length": 700 * 1024})).await.unwrap();
        assert_eq!(ok.as_str().unwrap().len(), 700 * 1024);
    }

    #[tokio::test]
    async fn a_fifo_never_blocks() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::FilesPlugin]);
        call(&env, &c, "fs.write", json!({"path": "seed", "data": ""})).await.unwrap();
        let files = env.ctx.paths().plugin_files_dir(&c.plugin.id);
        rustix::fs::mknodat(
            rustix::fs::CWD,
            files.join("fifo"),
            rustix::fs::FileType::Fifo,
            Mode::from_raw_mode(0o600),
            0,
        )
        .unwrap();
        let r =
            tokio::time::timeout(std::time::Duration::from_secs(5), call(&env, &c, "fs.read", json!({"path": "fifo"})))
                .await;
        assert_eq!(r.expect("did not block").unwrap_err().code, ErrorCode::Einval);
        let e = call(&env, &c, "fs.write", json!({"path": "fifo", "data": "x", "append": true})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
    }

    /// Attack: a plugin with `files.plugin` fills the disk with directories. Each `fs.write`
    /// of a deep path makes up to 127 directories (4 KiB each on most file systems) that the
    /// byte quota does not count. Once `files/` holds [`MAX_ENTRIES`] entries every write must
    /// be refused *before* a directory is made, or 50 calls/s keep adding ~25 MiB/s.
    #[tokio::test]
    async fn refused_writes_create_no_directories() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::FilesPlugin]);
        call(&env, &c, "fs.write", json!({"path": "seed.txt", "data": ""})).await.unwrap();
        let files = env.ctx.paths().plugin_files_dir(&c.plugin.id);
        // Plant entries directly (the plugin could make them the same way, 50 per second).
        let bulk = files.join("bulk");
        std::fs::create_dir(&bulk).unwrap();
        // seed.txt + bulk + the files in bulk = MAX_ENTRIES - 2: room for one directory and a file.
        for i in 0..MAX_ENTRIES - 4 {
            std::fs::File::create(bulk.join(format!("f{i}"))).unwrap();
        }
        // 120 directories in one call (the path stays within 256 characters).
        let deep = "a/".repeat(120) + "x.txt";
        let t0 = std::time::Instant::now();
        let e = call(&env, &c, "fs.write", json!({"path": deep, "data": "x"})).await.unwrap_err();
        let walk_ms = t0.elapsed().as_millis();
        assert_eq!(e.code, ErrorCode::Equota, "{}", e.message);
        assert!(!files.join("a").exists(), "no directory of a refused write is left behind");
        // net.fetch saveTo makes its parents the same way (before connecting) and is refused the
        // same way, before anything is fetched.
        const NET: &str = r#"{"manifestVersion":1,"id":"io.example.fs.test","name":"F","version":"1.0.0",
            "description":"d","api":"^1.1","permissions":["files.plugin","network"],"network":["api.example.com"]}"#;
        let n = env.call_ctx(NET, &[Permission::FilesPlugin, Permission::Network]);
        let e =
            call(&env, &n, "net.fetch", json!({"url": "https://api.example.com/x", "saveTo": deep})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota, "{}", e.message);
        assert!(!files.join("a").exists());
        // A write that fits (one new directory and one file) still works, and is the last one.
        call(&env, &c, "fs.write", json!({"path": "one/x.txt", "data": "x"})).await.unwrap();
        let root = confine::open_dir(&files).unwrap();
        assert_eq!(tree_usage(root.as_fd(), false).unwrap().entries, MAX_ENTRIES);
        let e = call(&env, &c, "fs.write", json!({"path": "two.txt", "data": "x"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        // Deleting makes room again.
        call(&env, &c, "fs.delete", json!({"path": "seed.txt"})).await.unwrap();
        call(&env, &c, "fs.write", json!({"path": "two.txt", "data": "x"})).await.unwrap();
        eprintln!("MEASURE fs_quota_walk_ms={walk_ms} entries={MAX_ENTRIES}");
    }
}
