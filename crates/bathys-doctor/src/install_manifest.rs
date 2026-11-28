// SPDX-License-Identifier: GPL-2.0-or-later
//! `$XDG_STATE_HOME/bathysphere/install-manifest.json` (SPEC §2, §9.4): every path the installer
//! creates, plus what hostd and `bathys home install` record (`{shortcut: <appid>}`).
//!
//! SPEC fixes the file and the shortcut entry but not the container. This module reads the forms
//! a writer may use (a JSON array of entries, an object with an `entries` array, or one entry per
//! line), keeps the form it finds when it appends, and creates a JSON array when the file is new.
//! Path entries are objects with `path` (also accepted: `file`, `dir`).

use std::io::Write;
use std::path::Path;

use serde_json::{json, Value};

/// One entry.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry(pub Value);

impl Entry {
    /// A recorded path, if this entry is one.
    pub fn path(&self) -> Option<&str> {
        ["path", "file", "dir"].iter().find_map(|k| self.0.get(*k).and_then(Value::as_str))
    }

    /// A recorded shortcut appid, if this entry is one.
    pub fn shortcut(&self) -> Option<u64> {
        self.0.get("shortcut").and_then(Value::as_u64)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    Array,
    Object,
    Lines,
}

fn parse(text: &str) -> Option<(Form, Value, Vec<Entry>)> {
    let t = text.trim();
    if t.is_empty() {
        return Some((Form::Array, Value::Array(vec![]), vec![]));
    }
    if let Ok(v) = serde_json::from_str::<Value>(t) {
        match &v {
            Value::Array(a) => return Some((Form::Array, v.clone(), a.iter().cloned().map(Entry).collect())),
            Value::Object(m) => {
                return match m.get("entries") {
                    Some(Value::Array(a)) => {
                        let e = a.iter().cloned().map(Entry).collect();
                        Some((Form::Object, v, e))
                    }
                    Some(_) => None,
                    // One entry on one line: the line form.
                    None => Some((Form::Lines, Value::Null, vec![Entry(v.clone())])),
                };
            }
            _ => return None,
        }
    }
    let mut e = Vec::new();
    for l in t.lines().filter(|l| !l.trim().is_empty()) {
        e.push(Entry(serde_json::from_str::<Value>(l).ok().filter(Value::is_object)?));
    }
    Some((Form::Lines, Value::Null, e))
}

/// The entries, or `None` when the file is missing or unreadable.
pub fn read(path: &Path) -> Option<Vec<Entry>> {
    let text = crate::fsx::read_small(path, 16 << 20)?;
    parse(&text).map(|p| p.2)
}

/// Append `entry` unless an equal entry is there; atomic (temp file, fsync, rename), never
/// following a symlink at `path`, file mode 0600. Returns whether it was added.
pub fn append(path: &Path, entry: Value) -> std::io::Result<bool> {
    use std::os::unix::fs::OpenOptionsExt;
    if path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "the install manifest is a symlink"));
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let (form, mut doc, entries) = parse(&text).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "the install manifest is not in a known form")
    })?;
    if entries.iter().any(|e| e.0 == entry) {
        return Ok(false);
    }
    let out = match form {
        Form::Array => {
            doc.as_array_mut().expect("array").push(entry);
            format!("{}\n", serde_json::to_string_pretty(&doc).unwrap_or_default())
        }
        Form::Object => {
            doc["entries"].as_array_mut().expect("entries").push(entry);
            format!("{}\n", serde_json::to_string_pretty(&doc).unwrap_or_default())
        }
        Form::Lines => {
            let mut t = text.clone();
            if !t.is_empty() && !t.ends_with('\n') {
                t.push('\n');
            }
            t.push_str(&entry.to_string());
            t.push('\n');
            t
        }
    };
    let dir = path.parent().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "no parent"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".install-manifest.{}.tmp", std::process::id()));
    {
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)?;
        f.write_all(out.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(true)
}

/// Remove every entry equal to `entry`; returns how many were removed.
pub fn remove(path: &Path, entry: &Value) -> std::io::Result<usize> {
    let Ok(text) = std::fs::read_to_string(path) else { return Ok(0) };
    let Some((form, mut doc, entries)) = parse(&text) else { return Ok(0) };
    let n = entries.iter().filter(|e| &e.0 == entry).count();
    if n == 0 {
        return Ok(0);
    }
    let out = match form {
        Form::Array => {
            doc.as_array_mut().expect("array").retain(|e| e != entry);
            format!("{}\n", serde_json::to_string_pretty(&doc).unwrap_or_default())
        }
        Form::Object => {
            doc["entries"].as_array_mut().expect("entries").retain(|e| e != entry);
            format!("{}\n", serde_json::to_string_pretty(&doc).unwrap_or_default())
        }
        Form::Lines => entries.iter().filter(|e| &e.0 != entry).map(|e| format!("{}\n", e.0)).collect(),
    };
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".install-manifest.{}.tmp", std::process::id()));
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path)?;
    Ok(n)
}

/// The Home shortcut entry.
pub fn shortcut_entry(appid: u32) -> Value {
    json!({"shortcut": appid})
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
        std::fs::write(&p, "{\"entries\":[{\"file\":\"/x\"}]}").unwrap();
        append(&p, shortcut_entry(1)).unwrap();
        assert_eq!(read(&p).unwrap().len(), 2);
        std::fs::write(&p, "\"x\"").unwrap();
        assert!(append(&p, shortcut_entry(1)).is_err());
        std::os::unix::fs::symlink("/etc/passwd", d.path().join("l.json")).unwrap();
        assert!(append(&d.path().join("l.json"), shortcut_entry(1)).is_err());
    }
}
