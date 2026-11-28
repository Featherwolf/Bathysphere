// SPDX-License-Identifier: GPL-2.0-or-later
//! Extraction of a checked [`Archive`] to disk (§3.1: files 0644, directories 0755, then the tree
//! is made read-only, 0444/0555).
//!
//! Extraction always goes into a fresh temporary directory next to the final location (same file
//! system), every file created with `O_EXCL` (never through an existing name or symlink), synced,
//! then made read-only. The caller moves the finished tree into place with one `rename`, so a
//! crash leaves either nothing or a complete tree, never a half-written version directory.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use bathys_proto::paths::{
    PACKAGE_DIR_MODE, PACKAGE_FILE_MODE, READONLY_DIR_MODE, READONLY_FILE_MODE,
};

use super::Archive;

/// Prefix of temporary extraction directories (recovery removes leftovers).
pub const TEMP_PREFIX: &str = ".tmp-";

/// fsync a directory (makes renames and creations inside it durable).
pub fn fsync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

fn set_mode(p: &Path, mode: u32) -> io::Result<()> {
    fs::set_permissions(p, fs::Permissions::from_mode(mode))
}

/// Remove `path` and everything below it, even when read-only, never following symlinks.
/// Missing paths are fine.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    let md = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if !md.file_type().is_dir() {
        return fs::remove_file(path);
    }
    set_mode(path, 0o700)?;
    for ent in fs::read_dir(path)? {
        remove_tree(&ent?.path())?;
    }
    fs::remove_dir(path)
}

fn write_tree(archive: &Archive, root: &Path) -> io::Result<()> {
    set_mode(root, PACKAGE_DIR_MODE)?;
    // BTreeSet order puts every parent before its children ("a" < "a/b").
    for d in &archive.dirs {
        let p = root.join(d);
        fs::DirBuilder::new().mode(PACKAGE_DIR_MODE).create(&p)?;
        set_mode(&p, PACKAGE_DIR_MODE)?;
    }
    for (rel, data) in &archive.files {
        let p = root.join(rel);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(PACKAGE_FILE_MODE)
            .open(&p)?;
        f.write_all(data)?;
        f.set_permissions(fs::Permissions::from_mode(PACKAGE_FILE_MODE))?;
        f.sync_all()?;
    }
    // Read-only: files first, then directories deepest first, then the root.
    for rel in archive.files.keys() {
        set_mode(&root.join(rel), READONLY_FILE_MODE)?;
    }
    for d in archive.dirs.iter().rev() {
        let p = root.join(d);
        fsync_dir(&p)?;
        set_mode(&p, READONLY_DIR_MODE)?;
    }
    fsync_dir(root)?;
    set_mode(root, READONLY_DIR_MODE)?;
    Ok(())
}

/// Extract into a new temporary directory inside `parent` and return its path. The tree is
/// complete, synced and read-only; the caller renames it into place (or removes it with
/// [`remove_tree`]).
pub fn extract_to_temp(archive: &Archive, parent: &Path) -> io::Result<PathBuf> {
    let tmp = tempfile::Builder::new()
        .prefix(TEMP_PREFIX)
        .tempdir_in(parent)?
        .keep();
    match write_tree(archive, &tmp) {
        Ok(()) => Ok(tmp),
        Err(e) => {
            let _ = remove_tree(&tmp);
            Err(e)
        }
    }
}

/// Extract into `parent/name`, which must not exist yet. Returns the final path.
pub fn extract_new(archive: &Archive, parent: &Path, name: &str) -> io::Result<PathBuf> {
    let dest = parent.join(name);
    if fs::symlink_metadata(&dest).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already exists", dest.display()),
        ));
    }
    let tmp = extract_to_temp(archive, parent)?;
    if let Err(e) = fs::rename(&tmp, &dest) {
        let _ = remove_tree(&tmp);
        return Err(e);
    }
    fsync_dir(parent)?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn extracts_read_only_tree() {
        let files: BTreeMap<String, Vec<u8>> = [
            ("manifest.json", &b"{}"[..]),
            ("assets/a/b.txt", b"deep"),
            ("main.js", b"1;"),
        ]
        .iter()
        .map(|(p, d)| ((*p).to_owned(), d.to_vec()))
        .collect();
        let bpk = crate::package::write::pack(&files).unwrap();
        let archive = Archive::read(&bpk).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let out = extract_new(&archive, dir.path(), "1.0.0").unwrap();
        assert_eq!(fs::read(out.join("assets/a/b.txt")).unwrap(), b"deep");
        let mode = |p: &Path| fs::symlink_metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&out), 0o555);
        assert_eq!(mode(&out.join("assets")), 0o555);
        assert_eq!(mode(&out.join("assets/a")), 0o555);
        assert_eq!(mode(&out.join("main.js")), 0o444);
        assert!(
            extract_new(&archive, dir.path(), "1.0.0").is_err(),
            "never over an existing version"
        );
        // No temporary directories left behind.
        let left: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left, vec![std::ffi::OsString::from("1.0.0")]);
        remove_tree(&out).unwrap();
        assert!(!out.exists());
    }

    #[test]
    fn remove_tree_does_not_follow_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("keep"), b"k").unwrap();
        let victim = dir.path().join("victim");
        fs::create_dir(&victim).unwrap();
        std::os::unix::fs::symlink(&outside, victim.join("link")).unwrap();
        remove_tree(&victim).unwrap();
        assert!(outside.join("keep").exists());
    }
}
