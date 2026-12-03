// SPDX-License-Identifier: GPL-2.0-or-later
//! `$XDG_STATE_HOME/bathysphere/install-manifest.json` (SPEC §2, §9.4): every path the installer
//! creates, plus what hostd and `bathys home add|remove` record (`{shortcut: <appid>}` and the
//! files and folders they make in a Steam folder).
//!
//! Forms: a JSON array of entries (what a new file gets), an object with an `entries` array
//! (other members are kept), or one JSON object per line (also a single object on its own).
//! Empty text is an empty array. installer/lib/manifest.awk reads and writes the same forms. A
//! writer keeps the form it finds. Path entries are objects with `path` (also accepted: `file`,
//! `dir`); a path entry may carry `removeIf`, a rule that must hold before uninstall removes it
//! ([`REMOVE_IF_EMPTY_SHORTCUTS`], [`REMOVE_IF_UNCHANGED`]). Unknown objects are kept and never
//! acted on.
//!
//! The Rust writers (this module, used by the CLI and hostd) hold an exclusive `flock` on
//! `install-manifest.lock` next to the manifest around each read-modify-rename, so two of them
//! never lose each other's entries. The installer scripts write only while hostd is stopped and
//! before or after the `bathys` runs they start. The file is replaced atomically (temporary file,
//! fsync, rename), never through a symlink, mode 0600.

use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use serde_json::{json, Value};

/// The lock file next to the manifest.
pub const LOCK_NAME: &str = "install-manifest.lock";
/// How long one holder can keep the lock before the writers waiting for it give up.
pub const LOCK_WAIT: Duration = Duration::from_secs(10);
/// `removeIf` of a `shortcuts.vdf` that Bathysphere created: uninstall removes it only while it
/// holds no shortcuts (the 13 bytes of an empty binary VDF list).
pub const REMOVE_IF_EMPTY_SHORTCUTS: &str = "empty-steam-shortcuts";
/// `removeIf` of a file whose content Bathysphere wrote: uninstall removes it only while its
/// SHA-256 is still the entry's `sha256` (the shortcuts backup).
pub const REMOVE_IF_UNCHANGED: &str = "unchanged";

/// One entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry(pub Value);

impl Entry {
    /// A recorded path, if this entry is one.
    pub fn path(&self) -> Option<&str> {
        entry_path(&self.0)
    }

    /// A recorded shortcut appid, if this entry is one.
    pub fn shortcut(&self) -> Option<u64> {
        self.0.get("shortcut").and_then(Value::as_u64)
    }

    /// The entry's `removeIf` rule, if any.
    pub fn remove_if(&self) -> Option<&str> {
        self.0.get("removeIf").and_then(Value::as_str)
    }

    /// The entry's `sha256` (with [`REMOVE_IF_UNCHANGED`]).
    pub fn sha256(&self) -> Option<&str> {
        self.0.get("sha256").and_then(Value::as_str)
    }
}

/// The path an entry records (`path`, `file` or `dir`).
pub fn entry_path(v: &Value) -> Option<&str> {
    ["path", "file", "dir"].iter().find_map(|k| v.get(*k).and_then(Value::as_str))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Array,
    Object,
    Lines,
}

fn parse(text: &str) -> Option<(Form, Value, Vec<Value>)> {
    let t = text.trim();
    if t.is_empty() {
        return Some((Form::Array, Value::Array(vec![]), vec![]));
    }
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        return match &v {
            Value::Array(a) => Some((Form::Array, v.clone(), a.clone())),
            Value::Object(m) => match m.get("entries") {
                Some(Value::Array(a)) => {
                    let e = a.clone();
                    Some((Form::Object, v, e))
                }
                Some(_) => None,
                // One entry on one line: the line form.
                None => Some((Form::Lines, Value::Null, vec![v.clone()])),
            },
            _ => None,
        };
    }
    let mut e = Vec::new();
    for l in t.lines().filter(|l| !l.trim().is_empty()) {
        e.push(serde_json::from_str::<Value>(l).ok().filter(Value::is_object)?);
    }
    Some((Form::Lines, Value::Null, e))
}

/// The entries, or `None` when the file is missing or unreadable.
pub fn read(path: &Path) -> Option<Vec<Entry>> {
    let text = crate::fsx::read_small(path, 16 << 20)?;
    parse(&text).map(|p| p.2.into_iter().map(Entry).collect())
}

/// The exclusive lock of the manifest at `path` (released when dropped).
#[derive(Debug)]
pub struct ManifestLock {
    _file: std::fs::File,
}

fn invalid(m: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, m.to_owned())
}

/// Take the lock of the manifest at `path`: `flock(LOCK_EX)` on [`LOCK_NAME`] in the same folder
/// (created 0600, never through a symlink). Gives up when one holder has kept it [`LOCK_WAIT`]: the
/// writer that takes it sets the lock file's mtime, and a waiter counts from the last change.
pub fn lock(path: &Path) -> std::io::Result<ManifestLock> {
    let dir = path.parent().ok_or_else(|| invalid("the install manifest path has no folder"))?;
    let lock = dir.join(LOCK_NAME);
    let f = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&lock)?;
    // Counted from the last time the lock was taken, not from the first try: a writer that lets it
    // go takes it straight back while the others sleep, so a waiter can lose every race.
    let (mut deadline, mut taken) = (Instant::now() + LOCK_WAIT, None);
    loop {
        use std::os::fd::AsRawFd;
        // SAFETY: flock only takes the descriptor, which `f` owns for the whole call.
        if unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            let _ = f.set_modified(SystemTime::now());
            return Ok(ManifestLock { _file: f });
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::EWOULDBLOCK) && e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
        if let Some(t) = f.metadata().and_then(|m| m.modified()).ok().filter(|t| taken != Some(*t)) {
            (deadline, taken) = (Instant::now() + LOCK_WAIT, Some(t));
        }
        if Instant::now() >= deadline {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                format!("another program has held {} for {} s", lock.display(), LOCK_WAIT.as_secs()),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn read_text(path: &Path) -> std::io::Result<String> {
    if path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(invalid("the install manifest is a symlink"));
    }
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

fn render(form: Form, mut doc: Value, text: &str, old: &[Value], new: &[Value]) -> String {
    match form {
        Form::Array => format!("{}\n", serde_json::to_string_pretty(&Value::Array(new.to_vec())).unwrap_or_default()),
        Form::Object => {
            doc["entries"] = Value::Array(new.to_vec());
            format!("{}\n", serde_json::to_string_pretty(&doc).unwrap_or_default())
        }
        // Only appended to a file that is one entry per line: the existing lines stay as they
        // were written. (A single object over several lines is rewritten below: a line after it
        // would leave a file in no form.)
        Form::Lines
            if new.len() >= old.len()
                && new[..old.len()] == *old
                && text.lines().filter(|l| !l.trim().is_empty()).count() == old.len() =>
        {
            let mut t = text.to_owned();
            if !t.is_empty() && !t.ends_with('\n') {
                t.push('\n');
            }
            for e in &new[old.len()..] {
                t.push_str(&e.to_string());
                t.push('\n');
            }
            t
        }
        Form::Lines => new.iter().map(|e| format!("{e}\n")).collect(),
    }
}

fn write_atomic(path: &Path, out: &str) -> std::io::Result<()> {
    let dir = path.parent().ok_or_else(|| invalid("no parent"))?;
    let tmp = dir.join(format!(".install-manifest.{}.tmp", std::process::id()));
    // We hold the lock: a file of that name is a leftover of a killed writer with our pid.
    let _ = std::fs::remove_file(&tmp);
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)?;
        f.write_all(out.as_bytes())?;
        f.sync_all()?;
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// Change the entries under the lock: `f` gets every entry (as JSON, in file order) and may
/// change, add or remove entries; the file is rewritten in the form it has (a new one is a JSON
/// array) only when they changed. A manifest that cannot be decoded, or is a symlink, is never
/// changed: that is an error. When the manifest's folder does not exist and `f` changes nothing,
/// nothing is created; otherwise the folder is created (mode 0700) and `f` runs again under the
/// lock. Returns what `f` returned on the entries that were written.
pub fn edit<T>(path: &Path, mut f: impl FnMut(&mut Vec<Value>) -> T) -> std::io::Result<T> {
    let dir = path.parent().ok_or_else(|| invalid("the install manifest path has no folder"))?;
    if !dir.exists() {
        let mut none = Vec::new();
        let t = f(&mut none);
        if none.is_empty() {
            return Ok(t);
        }
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let _lock = lock(path)?;
    let text = read_text(path)?;
    let (form, doc, old) = parse(&text).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "the install manifest is not in a known form")
    })?;
    let mut new = old.clone();
    let t = f(&mut new);
    if new != old {
        write_atomic(path, &render(form, doc, &text, &old, &new))?;
    }
    Ok(t)
}

/// Append `entry` unless an equal entry is there (under the lock, atomically, mode 0600, never
/// through a symlink). Returns whether it was added.
pub fn append(path: &Path, entry: Value) -> std::io::Result<bool> {
    edit(path, |e| {
        if e.contains(&entry) {
            false
        } else {
            e.push(entry.clone());
            true
        }
    })
}

/// Remove every entry equal to `entry`; returns how many were removed. A missing manifest has
/// none (nothing is created).
pub fn remove(path: &Path, entry: &Value) -> std::io::Result<usize> {
    if !path.exists() && path.symlink_metadata().is_err() {
        return Ok(0);
    }
    edit(path, |e| {
        let n = e.len();
        e.retain(|x| x != entry);
        n - e.len()
    })
}

/// Does an entry record the path `p` (as `path`, `file` or `dir`, compared as written)?
pub fn records(entries: &[Value], p: &str) -> bool {
    entries.iter().any(|e| entry_path(e) == Some(p))
}

/// The Home shortcut entry.
pub fn shortcut_entry(appid: u32) -> Value {
    json!({"shortcut": appid})
}

/// A folder Bathysphere created (uninstall removes it with rmdir, so only while it is empty).
pub fn dir_entry(p: &str) -> Value {
    json!({"dir": p})
}

/// A `shortcuts.vdf` Bathysphere created ([`REMOVE_IF_EMPTY_SHORTCUTS`]).
pub fn empty_shortcuts_entry(p: &str) -> Value {
    json!({"file": p, "removeIf": REMOVE_IF_EMPTY_SHORTCUTS})
}

/// A file Bathysphere wrote with content of SHA-256 `sha256` ([`REMOVE_IF_UNCHANGED`]).
pub fn unchanged_entry(p: &str, sha256: &str) -> Value {
    json!({"file": p, "removeIf": REMOVE_IF_UNCHANGED, "sha256": sha256.to_ascii_lowercase()})
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forms_are_kept() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.json");
        assert!(append(&p, shortcut_entry(7)).unwrap());
        assert!(!append(&p, shortcut_entry(7)).unwrap(), "no duplicates");
        assert!(serde_json::from_str::<Value>(&std::fs::read_to_string(&p).unwrap()).unwrap().is_array());
        std::fs::write(&p, "{\"path\":\"/home/d/.local/lib/bathysphere\"}\n").unwrap();
        append(&p, shortcut_entry(9)).unwrap();
        let e = read(&p).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].path(), Some("/home/d/.local/lib/bathysphere"));
        assert_eq!(e[1].shortcut(), Some(9));
        assert_eq!(remove(&p, &shortcut_entry(9)).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"path\":\"/home/d/.local/lib/bathysphere\"}\n");
        std::fs::write(&p, "{\"entries\":[{\"file\":\"/x\"}],\"note\":1}").unwrap();
        append(&p, shortcut_entry(1)).unwrap();
        assert_eq!(read(&p).unwrap().len(), 2);
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        assert_eq!(v["note"], 1, "other members are kept");
        std::fs::write(&p, "\"x\"").unwrap();
        assert!(append(&p, shortcut_entry(1)).is_err());
        assert!(remove(&p, &shortcut_entry(1)).is_err(), "a manifest that cannot be decoded is never changed");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "\"x\"");
        std::os::unix::fs::symlink("/etc/passwd", d.path().join("l.json")).unwrap();
        assert!(append(&d.path().join("l.json"), shortcut_entry(1)).is_err());
        assert!(remove(&d.path().join("l.json"), &shortcut_entry(1)).is_err());
    }

    #[test]
    fn line_form_keeps_lines_as_written() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.json");
        let text = "{ \"dir\" : \"/a\" }\n{\"shortcut\":5}\n";
        std::fs::write(&p, text).unwrap();
        append(&p, dir_entry("/b")).unwrap();
        assert_eq!(std::fs::read_to_string(&p).unwrap(), format!("{text}{{\"dir\":\"/b\"}}\n"));
        assert_eq!(remove(&p, &shortcut_entry(5)).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "{\"dir\":\"/a\"}\n{\"dir\":\"/b\"}\n");
    }

    /// A single object written over several lines is the line form with one entry: a writer
    /// rewrites it one entry per line, so every reader (this one, manifest.awk) can still read
    /// it. Appending a line after the pretty-printed object would leave a file in no form.
    #[test]
    fn a_pretty_single_object_is_rewritten_one_entry_per_line() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.json");
        std::fs::write(&p, "{\n  \"path\": \"/home/d/.local/lib/bathysphere\"\n}\n").unwrap();
        assert!(append(&p, shortcut_entry(9)).unwrap());
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "{\"path\":\"/home/d/.local/lib/bathysphere\"}\n{\"shortcut\":9}\n"
        );
        let e = read(&p).expect("still readable");
        assert_eq!((e.len(), e[0].path(), e[1].shortcut()), (2, Some("/home/d/.local/lib/bathysphere"), Some(9)));
        assert!(append(&p, dir_entry("/b")).unwrap(), "and writable");
        assert_eq!(read(&p).unwrap().len(), 3);
    }

    #[test]
    fn edit_and_entry_helpers() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("state/m.json");
        // Nothing to do: nothing is created.
        assert_eq!(remove(&p, &shortcut_entry(1)).unwrap(), 0);
        assert!(!edit(&p, |_| false).unwrap());
        assert!(!p.parent().unwrap().exists());
        // A change creates the folder (0700), the lock and the manifest (0600).
        edit(&p, |e| e.push(unchanged_entry("/s/shortcuts.vdf.bathysphere-backup", &"AB".repeat(32)))).unwrap();
        use std::os::unix::fs::PermissionsExt;
        let mode = |q: &Path| std::fs::metadata(q).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(p.parent().unwrap()), 0o700);
        assert_eq!(mode(&p), 0o600);
        assert_eq!(mode(&p.with_file_name(LOCK_NAME)), 0o600);
        let e = read(&p).unwrap();
        assert_eq!(e[0].remove_if(), Some(REMOVE_IF_UNCHANGED));
        assert_eq!(e[0].sha256(), Some("ab".repeat(32).as_str()), "stored lowercase");
        let entries: Vec<Value> = e.into_iter().map(|e| e.0).collect();
        assert!(records(&entries, "/s/shortcuts.vdf.bathysphere-backup"));
        assert!(!records(&entries, "/s/shortcuts.vdf"));
        assert_eq!(empty_shortcuts_entry("/v")["removeIf"], REMOVE_IF_EMPTY_SHORTCUTS);
        assert_eq!(dir_entry("/v"), json!({"dir": "/v"}));
        // An unchanged edit does not rewrite the file.
        let before = std::fs::metadata(&p).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(20));
        edit(&p, |_| ()).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), before);
        // A symlinked lock is refused.
        let q = d.path().join("other/m.json");
        std::fs::create_dir_all(q.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink("/etc/hostname", q.with_file_name(LOCK_NAME)).unwrap();
        assert!(append(&q, shortcut_entry(1)).is_err());
    }

    /// Writers in parallel processes never lose each other's entries: each holds the lock around
    /// its read-modify-rename. (Threads stand in for processes: `flock` locks belong to the open
    /// file, and each call opens the lock file anew.)
    #[test]
    fn concurrent_writers_keep_every_entry() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.json");
        let threads: Vec<_> = (0..8u32)
            .map(|t| {
                let p = p.clone();
                std::thread::spawn(move || {
                    for i in 0..25u32 {
                        append(&p, shortcut_entry(t * 1000 + i)).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(read(&p).unwrap().len(), 200);
        // A held lock makes a writer wait.
        let held = lock(&p).unwrap();
        let p2 = p.clone();
        let t0 = Instant::now();
        let w = std::thread::spawn(move || append(&p2, shortcut_entry(999_999)).unwrap());
        std::thread::sleep(Duration::from_millis(200));
        drop(held);
        assert!(w.join().unwrap());
        assert!(t0.elapsed() >= Duration::from_millis(200));
    }

    /// A writer that takes the lock straight back, again and again for longer than [`LOCK_WAIT`],
    /// does not time out one waiting for it: the wait counts from the last time the lock was taken.
    #[test]
    fn taking_the_lock_back_again_and_again_does_not_time_out_a_waiter() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.json");
        let mut held = lock(&p).unwrap();
        let p2 = p.clone();
        let w = std::thread::spawn(move || append(&p2, shortcut_entry(1)));
        let t0 = Instant::now();
        while t0.elapsed() < LOCK_WAIT + Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(500));
            drop(held);
            held = lock(&p).unwrap();
        }
        drop(held);
        assert!(w.join().unwrap().unwrap());
    }

    const WRITER_ENV: &str = "BATHYS_TEST_MANIFEST_WRITER";

    /// The writer process of [`concurrent_writer_processes_in_every_form`]; does nothing unless
    /// that test started it (`<manifest path>|<first appid>`).
    #[test]
    fn manifest_writer_child() {
        let Some(spec) = std::env::var_os(WRITER_ENV) else { return };
        let spec = spec.into_string().unwrap();
        let (path, base) = spec.rsplit_once('|').unwrap();
        let base: u32 = base.parse().unwrap();
        for i in 0..25 {
            append(Path::new(path), shortcut_entry(base + i)).unwrap();
        }
    }

    /// Writers in separate processes (and threads of this one, at the same time) never lose an
    /// entry, in every form a manifest can have, and the form is kept.
    #[test]
    fn concurrent_writer_processes_in_every_form() {
        let exe = std::env::current_exe().unwrap();
        let forms = [
            ("array", "[]\n"),
            ("object", "{\"version\": 1, \"entries\": [{\"dir\": \"/a\"}]}\n"),
            ("lines", "{\"path\":\"/x\"}\n{\"dir\":\"/y\"}\n"),
            ("one object", "{\"dir\": \"/z\"}"),
            ("one object over lines", "{\n  \"dir\": \"/z\"\n}\n"),
        ];
        for (form, init) in forms {
            let d = tempfile::tempdir().unwrap();
            let p = d.path().join("install-manifest.json");
            std::fs::write(&p, init).unwrap();
            let before = read(&p).unwrap().len();
            let kids: Vec<_> = (1..=4u32)
                .map(|k| {
                    std::process::Command::new(&exe)
                        .args(["--exact", "install_manifest::tests::manifest_writer_child", "--test-threads=1", "-q"])
                        .env(WRITER_ENV, format!("{}|{}", p.display(), k * 1000))
                        .stdout(std::process::Stdio::null())
                        .spawn()
                        .unwrap()
                })
                .collect();
            let threads: Vec<_> = (5..=6u32)
                .map(|k| {
                    let p = p.clone();
                    std::thread::spawn(move || {
                        for i in 0..25 {
                            append(&p, shortcut_entry(k * 1000 + i)).unwrap();
                        }
                    })
                })
                .collect();
            for mut k in kids {
                assert!(k.wait().unwrap().success(), "{form}: a writer failed");
            }
            for t in threads {
                t.join().unwrap();
            }
            let e = read(&p).unwrap_or_else(|| panic!("{form}: unreadable after the writers"));
            assert_eq!(e.len(), before + 150, "{form}: every entry is there");
            let text = std::fs::read_to_string(&p).unwrap();
            match form {
                "array" => assert!(serde_json::from_str::<Value>(&text).unwrap().is_array(), "{form}"),
                "object" => assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["version"], 1, "{form}"),
                _ => assert_eq!(text.lines().count(), before + 150, "{form}: one entry per line"),
            }
        }
    }
}
