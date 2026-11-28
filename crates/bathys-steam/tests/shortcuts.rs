// SPDX-License-Identifier: GPL-2.0-or-later
//! Binary `shortcuts.vdf`: byte-exact round trip, app id computation and ownership rules.

mod common;

use std::fs;
use std::path::PathBuf;

use bathys_steam::shortcuts::{
    backup_path, remove_owned_shortcut, shortcut_appid, shortcut_game_id, upsert_owned_shortcut, ShortcutSpec,
    ShortcutsFile, DEFAULT_TAG,
};
use bathys_steam::vdf::binary::{Document, Value};
use common::*;

fn fixture_bytes() -> Vec<u8> {
    fs::read(common::fixtures().join("home/.local/share/Steam/userdata/39734273/config/shortcuts.vdf")).unwrap()
}

/// The serialized bytes of each existing entry, to prove we never touch them.
fn entry_bytes(file: &ShortcutsFile) -> Vec<(Vec<u8>, Vec<u8>)> {
    let map = file.document().root.get_map("shortcuts").unwrap();
    map.entries
        .iter()
        .map(|e| {
            let mut root = bathys_steam::vdf::binary::Map::new();
            root.entries.push(e.clone());
            let doc = Document { root, end_byte: 0x08, root_terminated: false };
            (e.key.clone(), doc.to_bytes())
        })
        .collect()
}

#[test]
fn byte_exact_round_trip() {
    let bytes = fixture_bytes();
    let doc = Document::parse(&bytes).unwrap();
    assert!(doc.root_terminated);
    assert_eq!(doc.to_bytes(), bytes);
    let file = ShortcutsFile::from_bytes(&bytes).unwrap();
    assert_eq!(file.to_bytes(), bytes);
    // The invalid-UTF-8 byte in entry 1's ShortcutPath survives.
    let e1 = doc.root.get_map("shortcuts").unwrap().get_map("1").unwrap();
    assert_eq!(e1.get("ShortcutPath"), Some(&Value::String(b"/opt/old/caf\xe9.desktop".to_vec())));
}

#[test]
fn appids_match_an_independent_crc32() {
    // Reference values from Python's zlib.crc32 (see tests/common).
    assert_eq!(shortcut_appid("\"/usr/bin/retroarch\"", "RetroArch"), RETROARCH_APPID);
    assert_eq!(shortcut_appid("\"/opt/old/game.sh\"", "Old Game"), OLD_GAME_APPID);
    let list = ShortcutsFile::from_bytes(&fixture_bytes()).unwrap().list();
    assert_eq!(list.len(), 3);
    let ra = &list[0];
    assert_eq!((ra.appid, ra.appid_stored), (RETROARCH_APPID, true));
    assert_eq!(ra.app_name, "RetroArch");
    assert_eq!(ra.exe, "\"/usr/bin/retroarch\"");
    assert_eq!(ra.tags, ["favorite", "Emulators"]);
    assert_eq!(ra.last_play_time, 1_700_000_000);
    assert!(ra.allow_overlay && !ra.is_hidden && !ra.is_ours());
    // Entry 1 has no appid field and lowercase keys: computed id, case-insensitive reads.
    let old = &list[1];
    assert_eq!((old.appid, old.appid_stored), (OLD_GAME_APPID, false));
    assert_eq!(old.app_name, "Old Game");
    assert!(old.is_hidden);
    assert_eq!(old.owner_key, None, "a near-miss token is not ours");
    // Entry 2 looks like ours (name, tag, launch options) but has no token.
    let look = &list[2];
    assert_eq!(look.appid, LOOKALIKE_APPID);
    assert_eq!(look.tags, [DEFAULT_TAG]);
    assert!(!look.is_ours());
    assert_eq!(shortcut_game_id(RETROARCH_APPID), (u64::from(RETROARCH_APPID) << 32) | 0x0200_0000);
    assert_eq!(shortcut_game_id(RETROARCH_APPID).to_string(), "17115546963534675968");
}

fn spec() -> ShortcutSpec {
    ShortcutSpec::home("/home/deck/.local/lib/bathysphere/bin/bathys-overlay")
}

#[test]
fn create_update_remove_only_ours() {
    let env = fixture_env();
    let path = env.user_config(MAIN_ACCOUNT).join("shortcuts.vdf");
    let original = fs::read(&path).unwrap();
    let before = entry_bytes(&ShortcutsFile::from_bytes(&original).unwrap());

    // Create.
    let w = upsert_owned_shortcut(&path, &spec(), false).unwrap();
    assert!(w.created && w.changed && !w.steam_running && w.warning.is_none());
    let exe = "\"/home/deck/.local/lib/bathysphere/bin/bathys-overlay\"";
    assert_eq!(w.appid, shortcut_appid(exe, "Bathysphere"));
    assert_eq!(w.game_id, shortcut_game_id(w.appid).to_string());
    assert_eq!(w.backup.as_deref(), Some(backup_path(&path).as_path()));
    assert_eq!(fs::read(backup_path(&path)).unwrap(), original, "backup is the previous file");

    let file = ShortcutsFile::load(&path).unwrap();
    let after = entry_bytes(&file);
    assert_eq!(&after[..3], &before[..], "existing entries are byte-identical");
    let ours = file.find_owned("home").unwrap();
    assert_eq!(ours.entry_key, "3");
    assert_eq!(ours.exe, exe);
    assert_eq!(ours.start_dir, "\"/home/deck/.local/lib/bathysphere/bin\"");
    assert_eq!(ours.launch_options, "--mode home --bathys-shortcut=home");
    assert_eq!(ours.tags, [DEFAULT_TAG]);
    assert!(ours.allow_overlay && ours.allow_desktop_config);

    // Same spec again: nothing to write.
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    let w2 = upsert_owned_shortcut(&path, &spec(), false).unwrap();
    assert!(!w2.created && !w2.changed && w2.backup.is_none());
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), mtime);

    // The user hides it and adds a tag; we move the exe. The app id stays, user edits stay.
    let mut f = ShortcutsFile::load(&path).unwrap();
    {
        let bytes = f.to_bytes();
        let mut doc = Document::parse(&bytes).unwrap();
        let e = doc.root.get_map_mut("shortcuts").unwrap().get_map_mut("3").unwrap();
        e.set("IsHidden", Value::Int32(1));
        e.get_map_mut("tags").unwrap().push("1", Value::string("Favorites"));
        fs::write(&path, doc.to_bytes()).unwrap();
        f = ShortcutsFile::load(&path).unwrap();
    }
    assert!(f.find_owned("home").unwrap().is_hidden);
    let moved = ShortcutSpec { exe: PathBuf::from("/opt/bathysphere/bin/bathys-overlay"), ..spec() };
    let w3 = upsert_owned_shortcut(&path, &moved, true).unwrap();
    assert!(!w3.created && w3.changed);
    assert_eq!(w3.appid, w.appid, "app id is stable across updates");
    assert!(w3.steam_running && w3.warning.as_deref().unwrap().contains("Steam is running"));
    let ours = ShortcutsFile::load(&path).unwrap().find_owned("home").unwrap();
    assert_eq!(ours.exe, "\"/opt/bathysphere/bin/bathys-overlay\"");
    assert!(ours.is_hidden, "user's IsHidden kept");
    assert_eq!(ours.tags, [DEFAULT_TAG, "Favorites"]);
    assert_eq!(&entry_bytes(&ShortcutsFile::load(&path).unwrap())[..3], &before[..]);

    // Remove: only ours goes; the look-alike stays; file returns to the original bytes.
    let r = remove_owned_shortcut(&path, "home", false).unwrap().unwrap();
    assert_eq!(r.appid, w.appid);
    assert_eq!(fs::read(&path).unwrap(), original, "removing ours restores the exact original file");
    assert!(remove_owned_shortcut(&path, "home", false).unwrap().is_none());
    assert!(remove_owned_shortcut(&path, "other", false).unwrap().is_none());
    let left = ShortcutsFile::load(&path).unwrap().list();
    assert_eq!(left.len(), 3);
    assert_eq!(left[2].app_name, "Bathysphere");
}

#[test]
fn the_first_backup_is_kept_and_a_backup_path_bathysphere_did_not_make_is_never_written() {
    let env = fixture_env();
    let path = env.user_config(MAIN_ACCOUNT).join("shortcuts.vdf");
    let original = fs::read(&path).unwrap();
    let backup = backup_path(&path);
    // The first change backs up the file as it was; later changes keep that backup.
    let w = upsert_owned_shortcut(&path, &spec(), false).unwrap();
    assert_eq!(w.backup.as_deref(), Some(backup.as_path()));
    let moved = ShortcutSpec { exe: PathBuf::from("/opt/bathysphere/bin/bathys-overlay"), ..spec() };
    let w2 = upsert_owned_shortcut(&path, &moved, false).unwrap();
    assert!(w2.changed && w2.backup.is_none(), "the first backup is kept");
    let r = remove_owned_shortcut(&path, "home", false).unwrap().unwrap();
    assert!(r.backup.is_none());
    assert_eq!(fs::read(&backup).unwrap(), original, "still the file from before Bathysphere's first change");

    // A file at the backup path that Bathysphere did not make is never replaced.
    fs::write(&backup, b"the user's own notes").unwrap();
    let w = upsert_owned_shortcut(&path, &spec(), false).unwrap();
    assert!(w.changed && w.backup.is_none());
    assert_eq!(fs::read(&backup).unwrap(), b"the user's own notes");
    remove_owned_shortcut(&path, "home", false).unwrap().unwrap();

    // A symlink there is never followed: the file it points to is untouched, and nothing is
    // created through a dangling one.
    fs::remove_file(&backup).unwrap();
    let victim = env.root().join("victim.txt");
    fs::write(&victim, b"precious").unwrap();
    std::os::unix::fs::symlink(&victim, &backup).unwrap();
    let w = upsert_owned_shortcut(&path, &spec(), false).unwrap();
    assert!(w.changed && w.backup.is_none());
    assert_eq!(fs::read(&victim).unwrap(), b"precious");
    assert!(fs::symlink_metadata(&backup).unwrap().file_type().is_symlink(), "the link stays as it was");
    remove_owned_shortcut(&path, "home", false).unwrap().unwrap();
    fs::remove_file(&backup).unwrap();
    let nowhere = env.root().join("nowhere.txt");
    std::os::unix::fs::symlink(&nowhere, &backup).unwrap();
    upsert_owned_shortcut(&path, &spec(), false).unwrap();
    assert!(!nowhere.exists(), "nothing written through a dangling link");
    assert!(fs::read(&path).map(|b| !b.is_empty()).unwrap(), "the shortcut was still written");
}

#[test]
fn missing_file_is_created_without_backup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("userdata/5/config/shortcuts.vdf");
    let w = upsert_owned_shortcut(&path, &spec(), false).unwrap();
    assert!(w.created && w.backup.is_none());
    assert!(!backup_path(&path).exists());
    let file = ShortcutsFile::load(&path).unwrap();
    assert_eq!(file.list().len(), 1);
    assert_eq!(file.find_owned("home").unwrap().entry_key, "0");
    // Starts with the `shortcuts` map and ends with the two end bytes.
    let bytes = fs::read(&path).unwrap();
    assert!(bytes.starts_with(b"\x00shortcuts\x00\x000\x00\x02appid\x00"));
    assert!(bytes.ends_with(b"\x08\x08\x08"));
    // An empty (0-byte) file behaves like a missing one.
    fs::write(&path, b"").unwrap();
    assert!(ShortcutsFile::load(&path).unwrap().list().is_empty());
}

#[test]
fn appid_collision_with_foreign_shortcut_is_avoided() {
    // A foreign shortcut already uses the id our exe + name would produce.
    let exe = "\"/home/deck/.local/lib/bathysphere/bin/bathys-overlay\"";
    let ours_id = shortcut_appid(exe, "Bathysphere");
    let mut doc = Document::empty_shortcuts();
    let mut m = bathys_steam::vdf::binary::Map::new();
    m.push("appid", Value::Int32(ours_id as i32));
    m.push("AppName", Value::string("Bathysphere"));
    m.push("Exe", Value::string(exe));
    doc.root.get_map_mut("shortcuts").unwrap().push("0", Value::Map(m));
    let mut f = ShortcutsFile::from_bytes(&doc.to_bytes()).unwrap();
    let up = f.upsert_owned(&spec()).unwrap();
    assert!(up.created);
    assert_ne!(up.appid, ours_id);
    assert!(bathys_steam::shortcuts::is_shortcut_appid(up.appid));
    assert_eq!(f.list().len(), 2);
}

#[test]
fn rejects_bad_specs() {
    let mut f = ShortcutsFile::default();
    let bad_key = ShortcutSpec { key: "Home!".into(), ..spec() };
    assert_eq!(f.upsert_owned(&bad_key).unwrap_err().code(), "EINVAL");
    let quoted = ShortcutSpec { exe: PathBuf::from("/tmp/a\"b"), ..spec() };
    assert_eq!(f.upsert_owned(&quoted).unwrap_err().code(), "EINVAL");
    let empty = ShortcutSpec { app_name: String::new(), ..spec() };
    assert!(f.upsert_owned(&empty).is_err());
    assert!(f.list().is_empty());
}

#[test]
fn corrupt_file_is_an_error_and_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shortcuts.vdf");
    fs::write(&path, b"\x00shortcuts\x00\x00").unwrap();
    assert!(upsert_owned_shortcut(&path, &spec(), false).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"\x00shortcuts\x00\x00");
}

#[test]
fn duplicated_own_entries_are_all_removed_foreign_kept() {
    let mut f = ShortcutsFile::from_bytes(&fixture_bytes()).unwrap();
    let up = f.upsert_owned(&spec()).unwrap();
    // Duplicate our entry under another key (as a sync tool might).
    let mut doc = Document::parse(&f.to_bytes()).unwrap();
    let ours = doc.root.get_map("shortcuts").unwrap().get_map("3").unwrap().clone();
    doc.root.get_map_mut("shortcuts").unwrap().push("7", Value::Map(ours));
    let mut f = ShortcutsFile::from_bytes(&doc.to_bytes()).unwrap();
    assert_eq!(f.list().iter().filter(|s| s.is_ours()).count(), 2);
    assert_eq!(f.remove_owned("home"), Some(up.appid));
    assert_eq!(f.to_bytes(), fixture_bytes());
}
