// SPDX-License-Identifier: GPL-2.0-or-later
//! Removing a plugin's data (§2, §4): `data/plugin-data/<id>/` on purge and when a local
//! package replaces a catalog-installed plugin (or the reverse) without "Keep this plugin's
//! data"; `cache/media/<id>/` on every uninstall.
//!
//! Removal never follows a symlink: a planted link at the plugin's directory is removed as a
//! link, and `std::fs::remove_dir_all` does not follow links below it. A Python backend can make
//! directories its owner may not list (§5.5), so every directory is made `0700` first.

use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags};

use bathys_proto::paths::Paths;

use crate::types::PluginId;

/// How a directory is opened here: never through a symlink.
const DIR: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);

/// Remove `path` (a directory tree, a file or a symlink), never following a symlink; a missing
/// path is fine.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))?;
            open_up(rustix::fs::open(path, DIR, Mode::empty())?.as_fd())?;
            std::fs::remove_dir_all(path)
        }
        Ok(_) => std::fs::remove_file(path),
    }
}

/// Make every directory below `dir` `0700` (only entries listed as directories, each then opened [`DIR`]).
fn open_up(dir: BorrowedFd<'_>) -> io::Result<()> {
    for e in Dir::read_from(dir)? {
        let e = e?;
        let name = e.file_name();
        if e.file_type() == FileType::Directory && name != c"." && name != c".." {
            rustix::fs::chmodat(dir, name, Mode::RWXU, AtFlags::empty())?;
            open_up(rustix::fs::openat(dir, name, DIR, Mode::empty())?.as_fd())?;
        }
    }
    Ok(())
}

/// Delete `data/plugin-data/<id>/` (`storage.json`, `secrets.bin`, `files/`, artwork backups).
pub fn remove_plugin_data(paths: &Paths, id: &PluginId) -> io::Result<()> {
    remove_tree(&paths.plugin_data_dir(id))
}

/// Delete `cache/media/<id>/` (re-encoded images).
pub fn remove_media_cache(paths: &Paths, id: &PluginId) -> io::Result<()> {
    remove_tree(&paths.media_cache_dir(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_trees_and_never_follows_links() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        let id = PluginId::new("io.example.data.one").unwrap();
        let dir = paths.plugin_data_dir(&id);
        std::fs::create_dir_all(dir.join("files/sub")).unwrap();
        std::fs::write(dir.join("files/sub/a"), b"x").unwrap();
        remove_plugin_data(&paths, &id).unwrap();
        assert!(!dir.exists());
        remove_plugin_data(&paths, &id).unwrap();

        // A planted link to a directory outside is removed as a link; the target survives.
        let outside = d.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep"), b"k").unwrap();
        let cache = paths.media_cache_dir(&id);
        std::fs::create_dir_all(cache.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&outside, &cache).unwrap();
        remove_media_cache(&paths, &id).unwrap();
        assert!(std::fs::symlink_metadata(&cache).is_err());
        assert!(outside.join("keep").exists());
    }

    /// A backend's directories its owner may not list (`os.mkdir(p, 0o300)`, `os.chmod(p, 0)`) go too, below ones it
    /// made unreadable. (As root, which may list them anyway, this needs `CAP_DAC_OVERRIDE` and
    /// `CAP_DAC_READ_SEARCH` dropped to show anything.)
    #[test]
    fn removes_directories_their_owner_may_not_list() {
        let d = tempfile::tempdir().unwrap();
        let decky = d.path().join("decky");
        std::fs::create_dir_all(decky.join("runtime/id/inner")).unwrap();
        std::fs::write(decky.join("runtime/id/token"), b"t").unwrap();
        std::fs::write(decky.join("runtime/id/inner/x"), b"x").unwrap();
        for (dir, mode) in [("runtime/id/inner", 0o000), ("runtime/id", 0o300), ("runtime", 0o000)] {
            std::fs::set_permissions(decky.join(dir), std::fs::Permissions::from_mode(mode)).unwrap();
        }
        remove_tree(&decky).unwrap();
        assert!(!decky.exists());
    }
}
