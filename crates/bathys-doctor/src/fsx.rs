// SPDX-License-Identifier: GPL-2.0-or-later
//! Bounded, read-only file access, as kit v0 does it: a file Steam, Decky or a session script
//! writes is read only if it is a regular file of at most a given size, so a FIFO, a symlink loop
//! or a huge file cannot stall the probe or fill memory. Nothing here ever writes.

use std::fs::{self, File};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use serde_json::{json, Value};

/// Kernel attribute files and other small files: at most 64 KiB.
pub const SMALL: u64 = 64 * 1024;

/// The whole file as lossy UTF-8 when it is a regular, readable file of at most `max` bytes.
pub fn read_small(path: &Path, max: u64) -> Option<String> {
    read_bytes(path, max).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// The whole file when it is a regular, readable file of at most `max` bytes.
pub fn read_bytes(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    // sysfs reports 4096 and /proc 0 for every file, so the cap applies to what is read.
    let f = fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY).open(path).ok()?;
    let mut buf = Vec::new();
    f.take(max + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max {
        return None;
    }
    Some(buf)
}

/// Size of a regular file, if it is one.
pub fn size(path: &Path) -> Option<u64> {
    fs::metadata(path).ok().filter(|m| m.is_file()).map(|m| m.len())
}

/// Kit v0's `rd`: the first line, trimmed, non-printable characters replaced by spaces, at most
/// 200 characters; `None` when missing or empty.
pub fn first_line(path: &Path) -> Option<String> {
    let text = read_small(path, SMALL)?;
    clean_line(text.lines().next().unwrap_or(""))
}

/// Trim, replace non-printable ASCII and non-ASCII by spaces/`?`, cap at 200 characters.
pub fn clean_line(s: &str) -> Option<String> {
    let s: String = s.chars().map(|c| if c == '\t' || c.is_ascii_control() { ' ' } else { c }).collect();
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    Some(t.chars().take(200).collect())
}

/// Kit v0's `safe_token`: a short plain token (`[A-Za-z0-9_.:@+,=-]`, ≤ 64), else `None`.
pub fn safe_token(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.:@+,=-".contains(&b)))
        .then(|| s.to_owned())
}

/// Who owns a file, as the report says it.
pub fn owner_word(uid: u32, me: u32) -> &'static str {
    if uid == 0 {
        "root"
    } else if uid == me {
        "you"
    } else {
        "other"
    }
}

/// Mode, owner, group and readability of a path (following symlinks).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Perm {
    /// Octal mode with the special bits, e.g. `0644` or `4755`.
    pub mode: String,
    /// `root`, `you` or `other`.
    pub owner: &'static str,
    /// The group's gid.
    pub gid: u32,
    /// Every user may read it.
    pub world_readable: bool,
}

/// [`Perm`] of `path`, `None` if it does not exist.
pub fn perm(path: &Path, me: u32) -> Option<Perm> {
    let m = fs::metadata(path).ok()?;
    let bits = m.permissions().mode() & 0o7777;
    Some(Perm {
        mode: format!("{bits:04o}"),
        owner: owner_word(m.uid(), me),
        gid: m.gid(),
        world_readable: bits & 0o004 != 0,
    })
}

/// Group ids `useradd`/`groupadd` hand out to people (login.defs GID_MIN..GID_MAX defaults).
pub const USER_GIDS: std::ops::RangeInclusive<u32> = 1000..=60000;

/// A group name from a group file (`/etc/group` below the fixture root). System groups such as
/// `video` or a provider's group (system gids, from packages) are not personal; a group named
/// like the user is reported as `user-group`, and any other group in the people range
/// ([`USER_GIDS`]: a family member's or a friend's own group the user was added to) as
/// `user-range-group`, because its name is usually someone's login name.
pub fn group_name(group_file: &Path, gid: u32, user: &str) -> String {
    if gid == 0 {
        return "root".into();
    }
    let name = read_small(group_file, 4 << 20).and_then(|t| {
        t.lines().find_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            (f.len() > 2 && f[2] == gid.to_string()).then(|| f[0].to_owned())
        })
    });
    match name {
        Some(n) if !user.is_empty() && n == user => "user-group".into(),
        Some(_) if USER_GIDS.contains(&gid) => "user-range-group".into(),
        Some(n) => safe_token(&n).unwrap_or_else(|| "other".into()),
        None => format!("gid-{gid}"),
    }
}

/// Kit v0's `jfile`: `{path, exists, mode, owner, worldReadable, value}`; the value is read only
/// when every user may read the file and `with_value`. `group` (the group name) is added for the
/// Phase H files whose grants matter.
pub fn file_fact(
    real: &Path,
    logical: &str,
    me: u32,
    with_value: bool,
    group: Option<&dyn Fn(u32) -> String>,
) -> Value {
    match perm(real, me) {
        None => json!({"path": logical, "exists": false, "value": null}),
        Some(p) => {
            let value = if with_value && p.world_readable && fs::metadata(real).is_ok_and(|m| m.is_file()) {
                first_line(real).map(Value::String).unwrap_or(Value::Null)
            } else {
                Value::Null
            };
            let mut v = json!({"path": logical, "exists": true, "mode": p.mode, "owner": p.owner, "worldReadable": p.world_readable, "value": value});
            if let Some(g) = group {
                v["group"] = Value::String(g(p.gid));
            }
            v
        }
    }
}

/// Seconds since `path` was modified.
pub fn age_seconds(path: &Path) -> Option<u64> {
    let m = fs::symlink_metadata(path).ok()?.modified().ok()?;
    Some(std::time::SystemTime::now().duration_since(m).map(|d| d.as_secs()).unwrap_or(0))
}

/// Does a regular file contain `needle` (bounded by `max`)?
pub fn contains(path: &Path, needle: &[u8], max: u64) -> Option<bool> {
    let b = read_bytes(path, max)?;
    Some(b.windows(needle.len().max(1)).any(|w| w == needle))
}

/// Entries of a directory (names), sorted; empty when unreadable.
pub fn list_dir(path: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(path)
        .map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Is `path` a socket?
pub fn is_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::metadata(path).is_ok_and(|m| m.file_type().is_socket())
}

/// Open a file read-only without following a final symlink (archive inputs).
pub fn open_nofollow(path: &Path) -> std::io::Result<File> {
    fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_reads() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a");
        fs::write(&f, " hello\tworld \nsecond\n").unwrap();
        assert_eq!(first_line(&f).as_deref(), Some("hello world"));
        assert_eq!(read_small(&f, 3), None, "too big");
        let fifo = d.path().join("fifo");
        let c = std::ffi::CString::new(fifo.to_str().unwrap()).unwrap();
        // SAFETY: mkfifo on a fresh path.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
        assert_eq!(read_small(&fifo, SMALL), None, "a FIFO is never read");
        std::os::unix::fs::symlink("loop", d.path().join("loop")).unwrap();
        assert_eq!(read_small(&d.path().join("loop"), SMALL), None);
        assert_eq!(safe_token("stable"), Some("stable".into()));
        assert_eq!(safe_token("a b"), None);
        // The file is the test's own: "root" when the tests run as root, else "you" for our uid
        // and "other" for any other.
        // SAFETY: getuid cannot fail.
        let me = unsafe { libc::getuid() };
        assert_eq!(perm(&f, 12345).unwrap().owner, if me == 0 { "root" } else { "other" });
        assert_eq!(perm(&f, me).unwrap().owner, if me == 0 { "root" } else { "you" });
        assert!(file_fact(&d.path().join("missing"), "/x", 0, true, None)["exists"] == false);
    }
}
