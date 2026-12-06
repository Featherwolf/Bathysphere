// SPDX-License-Identifier: GPL-2.0-or-later
//! The helper's files: the root-owned paths it checks before every run (SPEC §12 Running) and,
//! in `/var/lib/bathysphere-helper` (§2), `approvals.json` (§12 Stored) and `runs.log` (§12 Logged).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use rustix::fs::{fstat, openat, FileType, Mode, OFlags, Stat, CWD};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The helper's own directory (root, 0700).
pub const DIR: &str = "/var/lib/bathysphere-helper";
const APPROVALS: &str = "approvals.json";
const LOG: &str = "runs.log";
const LOG_OLD: &str = "runs.log.1";
const LOG_MAX: u64 = 1 << 20;

/// `/`, or one name without `/` (the caller refuses `.` and `..`): with `O_NOFOLLOW` a symlink is
/// opened as itself, never followed, and [`root_only`] refuses it. Not `openat2`: the helper's unit
/// sets `RestrictSUIDSGID=`, under which systemd fails `openat2` with `ENOSYS`.
fn open_component(dir: BorrowedFd<'_>, name: &str) -> rustix::io::Result<OwnedFd> {
    openat(dir, name, OFlags::PATH | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
}

/// Opens `path` one component at a time without following symlinks, and checks that every
/// component, from `/` to the path itself, is owned by root and not writable by group or others.
pub fn check_root_path(path: &str) -> Result<Stat, String> {
    let fail = |why: String| format!("{path}: {why}");
    if !path.starts_with('/') {
        return Err(fail("not an absolute path".into()));
    }
    let mut fd = open_component(CWD, "/").map_err(|e| fail(e.to_string()))?;
    let mut stat = root_only(&fd).map_err(fail)?;
    for name in path.split('/').filter(|n| !n.is_empty()) {
        if name == "." || name == ".." {
            return Err(fail("names . or ..".into()));
        }
        fd = open_component(fd.as_fd(), name).map_err(|e| fail(e.to_string()))?;
        stat = root_only(&fd).map_err(fail)?;
    }
    Ok(stat)
}

fn root_only(fd: &OwnedFd) -> Result<Stat, String> {
    let stat = fstat(fd).map_err(|e| e.to_string())?;
    if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink {
        Err("a symbolic link".into())
    } else if stat.st_uid != 0 {
        Err("not owned by root".into())
    } else if stat.st_mode & 0o022 != 0 {
        Err("writable by group or others".into())
    } else {
        Ok(stat)
    }
}

/// [`check_root_path`] for a program: also a regular file.
pub fn check_program(path: &str) -> Result<(), String> {
    match FileType::from_raw_mode(check_root_path(path)?.st_mode) {
        FileType::RegularFile => Ok(()),
        _ => Err(format!("{path}: not a regular file")),
    }
}

/// `{<owner>: {<plugin id>: {<action id>: Approval}}}`, the owner being the approving user's uid in
/// decimal, or [`EVERYONE`] when they chose everyone on this device (§12 Approval).
pub type Approvals = BTreeMap<String, BTreeMap<String, BTreeMap<String, Approval>>>;
pub const EVERYONE: &str = "everyone";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Approval {
    pub sha256: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub params: BTreeMap<String, Value>,
    pub approved_at: u64,
}

/// Reads a file only the helper may read or write: a regular file, not a symlink, owned by the
/// helper's uid (root) with no permission for group or others.
fn read_private(path: &Path) -> io::Result<Vec<u8>> {
    let mut file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW).open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        let why = format!("{} is not the helper's own private file", path.display());
        return Err(io::Error::new(io::ErrorKind::InvalidData, why));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Reads `approvals.json`; none when it does not exist. A file that is not the helper's own, or
/// not valid, is an error, so nothing runs (fail closed).
pub fn read_approvals(dir: &Path) -> io::Result<Approvals> {
    match read_private(&dir.join(APPROVALS)) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Approvals::new()),
        Err(e) => Err(e),
    }
}

/// Replaces `approvals.json` atomically: a new 0600 file, synced, renamed over the old one, and
/// the directory synced.
pub fn write_approvals(dir: &Path, approvals: &Approvals) -> io::Result<()> {
    let tmp = dir.join(".approvals.json.tmp");
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    file.write_all(&serde_json::to_vec(approvals)?)?;
    file.sync_all()?;
    fs::rename(&tmp, dir.join(APPROVALS))?;
    File::open(dir)?.sync_all()
}

/// One request, as `runs.log` and the journal record it: exactly the fields of §12 Logged.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Record {
    /// Unix ms.
    pub at: u64,
    pub pid: i32,
    pub uid: u32,
    /// Whose approval allowed the request, or was given with it: an approvals.json owner; `null`
    /// before one is found.
    pub owner: Option<String>,
    /// `/proc/<pid>/exe`; `null` when unreadable.
    pub exe: Option<String>,
    /// The requester's systemd unit; `null` when unknown.
    pub unit: Option<String>,
    pub plugin: String,
    pub action: String,
    /// The action's SHA-256; `null` when its type, the request's SHA-256 or its params were refused.
    pub sha256: Option<String>,
    /// Whether a password came with the request.
    pub password: bool,
    pub outcome: Outcome,
    /// The exit code, when the action ran.
    pub code: Option<i32>,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Approved,
    Refused,
    Ran,
    Failed,
}

/// Appends one line to `runs.log` (0600), first moving a log that would pass 1 MiB to
/// `runs.log.1`, which it replaces (one rotation).
pub fn append_log(dir: &Path, line: &str) -> io::Result<()> {
    let path = dir.join(LOG);
    let len = fs::symlink_metadata(&path).map_or(0, |m| m.len());
    if len > 0 && len + line.len() as u64 + 1 > LOG_MAX {
        fs::rename(&path, dir.join(LOG_OLD))?;
    }
    let mut file =
        OpenOptions::new().append(true).create(true).mode(0o600).custom_flags(libc::O_NOFOLLOW).open(&path)?;
    file.write_all(format!("{line}\n").as_bytes())
}

/// Every record of `runs.log.1` and `runs.log`, oldest first.
pub fn read_log(dir: &Path) -> Vec<Record> {
    let lines =
        |name| read_private(&dir.join(name)).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    [LOG_OLD, LOG]
        .map(lines)
        .iter()
        .flat_map(|text| text.lines().filter_map(|l| serde_json::from_str(l).ok()))
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::os::unix::fs::{chown, symlink, PermissionsExt};

    /// A new directory whose whole chain is owned by root and not writable by others (under
    /// `/run`), or `None`, saying so, when the tests do not run as root.
    pub fn root_dir(test: &str) -> Option<tempfile::TempDir> {
        if !rustix::process::geteuid().is_root() {
            eprintln!("{test}: skipped: making a root-owned tree needs root");
            return None;
        }
        Some(tempfile::Builder::new().prefix("bathys-helper-test-").tempdir_in("/run").unwrap())
    }

    fn mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn s(path: &Path) -> &str {
        path.to_str().unwrap()
    }

    #[test]
    fn a_root_owned_path_passes() {
        assert!(check_root_path("/usr/bin/env").is_ok());
        assert!(check_program("/usr/bin/env").is_ok());
        assert!(check_program("/usr/bin").unwrap_err().contains("not a regular file"));
    }

    #[test]
    fn a_path_outside_root_owned_trees_is_refused() {
        for (path, why) in [
            ("/tmp", "writable by group or others"),
            ("usr/bin/env", "not an absolute path"),
            ("/usr/./bin/env", ". or .."),
            ("/usr/bin/../bin/env", ". or .."),
            ("/usr/bin/bathys-helper-test-missing", "No such file"),
        ] {
            let err = check_root_path(path).unwrap_err();
            assert!(err.contains(why), "{path}: {err}");
        }
    }

    #[test]
    fn a_symlink_anywhere_on_the_path_is_refused() {
        let Some(d) = root_dir("a_symlink_anywhere_on_the_path_is_refused") else { return };
        assert!(check_root_path(s(d.path())).is_ok());
        symlink("/usr/bin/env", d.path().join("link")).unwrap();
        symlink("/usr/bin", d.path().join("dir")).unwrap();
        for path in [d.path().join("link"), d.path().join("dir/env")] {
            let err = check_root_path(s(&path)).unwrap_err();
            assert!(err.contains("a symbolic link"), "{}: {err}", path.display());
        }
    }

    #[test]
    fn the_paths_are_checked_where_systemd_blocks_openat2() {
        // systemd's RestrictSUIDSGID=, which the helper's unit sets, fails openat2 with ENOSYS.
        let rules = [(libc::SYS_openat2, vec![])].into_iter().collect();
        let arch = std::env::consts::ARCH.try_into().unwrap();
        let filter = seccompiler::SeccompFilter::new(
            rules,
            seccompiler::SeccompAction::Allow,
            seccompiler::SeccompAction::Errno(libc::ENOSYS as u32),
            arch,
        )
        .unwrap();
        let bpf: seccompiler::BpfProgram = filter.try_into().unwrap();
        // Its own thread: the filter stays on it.
        std::thread::spawn(move || {
            seccompiler::apply_filter(&bpf).unwrap();
            let blocked = rustix::fs::openat2(CWD, "/", OFlags::PATH, Mode::empty(), rustix::fs::ResolveFlags::empty());
            assert_eq!(blocked.unwrap_err(), rustix::io::Errno::NOSYS);
            check_program("/usr/bin/env").unwrap();
            assert!(check_root_path("/tmp").unwrap_err().contains("writable by group or others"));
            // Symlinks and magic links, also without root (CI): refused by type, never followed.
            for path in ["/proc/self", "/proc/self/fd/0", "/proc/self/exe"] {
                assert!(check_root_path(path).unwrap_err().contains("a symbolic link"), "{path}");
            }
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_component_writable_by_group_or_others_is_refused() {
        let Some(d) = root_dir("a_component_writable_by_group_or_others_is_refused") else { return };
        for (dir_mode, file_mode) in [(0o775, 0o755), (0o757, 0o755), (0o755, 0o775), (0o755, 0o646)] {
            let sub = d.path().join(format!("{dir_mode:o}-{file_mode:o}"));
            fs::create_dir(&sub).unwrap();
            fs::write(sub.join("f"), "").unwrap();
            mode(&sub, dir_mode);
            mode(&sub.join("f"), file_mode);
            let err = check_root_path(s(&sub.join("f"))).unwrap_err();
            assert!(err.contains("writable by group or others"), "{}: {err}", sub.display());
        }
        let ok = d.path().join("ok");
        fs::create_dir(&ok).unwrap();
        fs::write(ok.join("f"), "").unwrap();
        mode(&ok.join("f"), 0o644);
        assert!(check_root_path(s(&ok.join("f"))).is_ok());
    }

    #[test]
    fn a_component_not_owned_by_root_is_refused() {
        let Some(d) = root_dir("a_component_not_owned_by_root_is_refused") else { return };
        let theirs = d.path().join("theirs");
        fs::create_dir(&theirs).unwrap();
        fs::write(theirs.join("f"), "").unwrap();
        fs::write(d.path().join("file"), "").unwrap();
        chown(&theirs, Some(65534), None).unwrap();
        chown(d.path().join("file"), Some(65534), None).unwrap();
        for path in [theirs.join("f"), d.path().join("file")] {
            let err = check_root_path(s(&path)).unwrap_err();
            assert!(err.contains("not owned by root"), "{}: {err}", path.display());
        }
    }

    pub fn approval(sha256: &str) -> Approval {
        Approval {
            sha256: sha256.into(),
            ty: "test.say".into(),
            params: BTreeMap::from([("word".into(), "hello".into())]),
            approved_at: 1,
        }
    }

    #[test]
    fn approvals_round_trip_and_none_is_empty() {
        let d = tempfile::tempdir().unwrap();
        assert!(read_approvals(d.path()).unwrap().is_empty());
        let say = BTreeMap::from([("say".into(), approval("ab"))]);
        let a = Approvals::from([("1000".into(), BTreeMap::from([("io.github.alice.say".into(), say)]))]);
        write_approvals(d.path(), &a).unwrap();
        assert_eq!(read_approvals(d.path()).unwrap(), a);
        let text = fs::read_to_string(d.path().join(APPROVALS)).unwrap();
        assert_eq!(
            text,
            r#"{"1000":{"io.github.alice.say":{"say":{"sha256":"ab","type":"test.say","params":{"word":"hello"},"approvedAt":1}}}}"#
        );
    }

    #[test]
    fn approvals_are_replaced_atomically_and_kept_private() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join(APPROVALS);
        write_approvals(d.path(), &Approvals::new()).unwrap();
        let before = fs::metadata(&path).unwrap().ino();
        // A leftover of an interrupted write, even a symlink, is replaced, not written through.
        fs::write(d.path().join("target"), "keep").unwrap();
        symlink(d.path().join("target"), d.path().join(".approvals.json.tmp")).unwrap();
        write_approvals(d.path(), &Approvals::from([("1000".into(), BTreeMap::new())])).unwrap();
        let meta = fs::metadata(&path).unwrap();
        assert_ne!(meta.ino(), before, "written to a new file and renamed into place");
        assert_eq!(meta.mode() & 0o777, 0o600);
        assert_eq!(meta.uid(), rustix::process::geteuid().as_raw());
        assert_eq!(fs::read_to_string(d.path().join("target")).unwrap(), "keep");
        assert!(!d.path().join(".approvals.json.tmp").exists());
        assert_eq!(read_approvals(d.path()).unwrap().len(), 1);
    }

    #[test]
    fn approvals_that_are_not_the_helpers_own_refuse_every_run() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join(APPROVALS);
        write_approvals(d.path(), &Approvals::new()).unwrap();
        mode(&path, 0o640);
        assert!(read_approvals(d.path()).is_err(), "readable by group");
        mode(&path, 0o600);
        fs::write(&path, "{not json").unwrap();
        assert!(read_approvals(d.path()).is_err(), "not valid");
        let extra = r#"{"1000":{"p":{"a":{"sha256":"ab","type":"t","params":{},"approvedAt":1,"extra":1}}}}"#;
        fs::write(&path, extra).unwrap();
        assert!(read_approvals(d.path()).is_err(), "an unknown field");
        fs::remove_file(&path).unwrap();
        fs::write(d.path().join("elsewhere"), "{}").unwrap();
        mode(&d.path().join("elsewhere"), 0o600);
        symlink(d.path().join("elsewhere"), &path).unwrap();
        assert!(read_approvals(d.path()).is_err(), "a symlink");
        if rustix::process::geteuid().is_root() {
            fs::remove_file(&path).unwrap();
            write_approvals(d.path(), &Approvals::new()).unwrap();
            chown(&path, Some(65534), None).unwrap();
            assert!(read_approvals(d.path()).is_err(), "owned by another uid");
        } else {
            eprintln!("approvals_that_are_not_the_helpers_own_refuse_every_run: owner case skipped: chown needs root");
        }
    }

    #[test]
    fn the_log_is_private_and_rotates_once_at_1_mib() {
        let d = tempfile::tempdir().unwrap();
        let line = |c: char| c.to_string().repeat(100 * 1024);
        for _ in 0..10 {
            append_log(d.path(), &line('a')).unwrap();
        }
        assert!(!d.path().join(LOG_OLD).exists(), "1,024,010 bytes still fit");
        append_log(d.path(), &line('b')).unwrap();
        assert_eq!(fs::read_to_string(d.path().join(LOG)).unwrap(), line('b') + "\n");
        assert_eq!(fs::metadata(d.path().join(LOG_OLD)).unwrap().len(), 10 * (100 * 1024 + 1));
        for _ in 0..10 {
            append_log(d.path(), &line('c')).unwrap();
        }
        let old = fs::read_to_string(d.path().join(LOG_OLD)).unwrap();
        assert!(old.starts_with('b') && !old.contains('a'), "the second rotation replaced runs.log.1");
        assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2, "no runs.log.2");
        for name in [LOG, LOG_OLD] {
            assert_eq!(fs::metadata(d.path().join(name)).unwrap().mode() & 0o777, 0o600, "{name}");
        }
    }

    #[test]
    fn the_log_is_read_oldest_first_from_both_files() {
        let d = tempfile::tempdir().unwrap();
        let record = |at| Record {
            at,
            pid: 1,
            uid: 1000,
            owner: None,
            exe: None,
            unit: None,
            plugin: "p".into(),
            action: "a".into(),
            sha256: None,
            password: false,
            outcome: Outcome::Refused,
            code: None,
            duration_ms: 0,
        };
        append_log(d.path(), &serde_json::to_string(&record(1)).unwrap()).unwrap();
        fs::rename(d.path().join(LOG), d.path().join(LOG_OLD)).unwrap();
        append_log(d.path(), &serde_json::to_string(&record(2)).unwrap()).unwrap();
        append_log(d.path(), "not a record").unwrap();
        assert_eq!(read_log(d.path()).iter().map(|r| r.at).collect::<Vec<_>>(), [1, 2]);
    }
}
