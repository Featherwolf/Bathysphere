// SPDX-License-Identifier: GPL-2.0-or-later
//! Removing a plugin's data (§2, §4): `data/plugin-data/<id>/` on purge and when a local
//! package replaces a catalog-installed plugin (or the reverse) without "Keep this plugin's
//! data"; `cache/media/<id>/` on every uninstall.
//!
//! Removal never follows a symlink: a planted link at the plugin's directory is removed as a
//! link, and `std::fs::remove_dir_all` does not follow links below it.

use std::io;
use std::path::Path;

use bathys_proto::paths::Paths;

use crate::types::PluginId;

/// Remove `path` (a directory tree, a file or a symlink), never following a symlink; a missing
/// path is fine.
pub fn remove_tree(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
    }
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
}
