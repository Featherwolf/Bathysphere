// SPDX-License-Identifier: GPL-2.0-or-later
//! The `.cef-enable-remote-debugging` flag: create/remove only our own, keep it for Decky.

use std::fs;
use std::os::unix::fs::symlink;

use bathys_steam::cdp::flag::{decky_installed, DebugFlag, DEBUG_FLAG_FILE};
use bathys_steam::InstallKind;

struct Env {
    _dir: tempfile::TempDir,
    home: std::path::PathBuf,
    state: std::path::PathBuf,
    native: std::path::PathBuf,
    flatpak: std::path::PathBuf,
}

fn env(with_flatpak: bool) -> Env {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let native = home.join(".local/share/Steam");
    fs::create_dir_all(&native).unwrap();
    fs::create_dir_all(home.join(".steam")).unwrap();
    symlink(&native, home.join(".steam/steam")).unwrap();
    let flatpak = home.join(".var/app/com.valvesoftware.Steam/data/Steam");
    if with_flatpak {
        fs::create_dir_all(&flatpak).unwrap();
    }
    let state = dir.path().join("state");
    Env { _dir: dir, home, state, native, flatpak }
}

#[test]
fn enable_then_disable_removes_only_ours() {
    let e = env(true);
    let flag = DebugFlag::new(&e.home, &e.state);
    let locs = flag.locations();
    assert_eq!(locs.len(), 2);
    assert_eq!(locs[0].kind, InstallKind::Native);
    assert_eq!(locs[0].path, fs::canonicalize(&e.native).unwrap().join(DEBUG_FLAG_FILE));
    assert_eq!(locs[1].kind, InstallKind::Flatpak);
    assert!(!flag.is_enabled().unwrap());

    let c = flag.enable().unwrap();
    assert_eq!(c.created.len(), 2);
    assert!(c.steam_restart_needed);
    assert!(e.native.join(DEBUG_FLAG_FILE).exists(), "written through the ~/.steam/steam symlink");
    assert!(e.flatpak.join(DEBUG_FLAG_FILE).exists());
    assert!(c.status.iter().all(|s| s.exists && s.created_by_us));
    // Enabling again changes nothing.
    let c = flag.enable().unwrap();
    assert!(c.created.is_empty() && !c.steam_restart_needed && c.kept.is_empty());

    let c = flag.disable(false).unwrap();
    assert_eq!(c.removed.len(), 2);
    assert!(c.steam_restart_needed);
    assert!(!flag.is_enabled().unwrap());
}

#[test]
fn foreign_flag_is_never_claimed_or_removed() {
    let e = env(false);
    fs::write(e.native.join(DEBUG_FLAG_FILE), b"").unwrap();
    let flag = DebugFlag::new(&e.home, &e.state);
    let c = flag.enable().unwrap();
    assert!(c.created.is_empty());
    assert_eq!(c.kept.len(), 1);
    assert!(!c.status[0].created_by_us);
    let c = flag.disable(false).unwrap();
    assert!(c.removed.is_empty());
    assert!(e.native.join(DEBUG_FLAG_FILE).exists());
}

#[test]
fn decky_keeps_our_flag() {
    let e = env(false);
    let sys = e.home.parent().unwrap().join("sys");
    fs::create_dir_all(&sys).unwrap();
    assert!(!decky_installed(&e.home, &sys));
    fs::create_dir_all(e.home.join("homebrew/services")).unwrap();
    fs::write(e.home.join("homebrew/services/PluginLoader"), b"").unwrap();
    assert!(decky_installed(&e.home, &sys));
    let sys2 = e.home.parent().unwrap().join("sys2");
    fs::create_dir_all(sys2.join("etc/systemd/system")).unwrap();
    fs::write(sys2.join("etc/systemd/system/plugin_loader.service"), b"").unwrap();
    assert!(decky_installed(&e.home.join("nowhere"), &sys2));

    let flag = DebugFlag::new(&e.home, &e.state);
    flag.enable().unwrap();
    let c = flag.disable(true).unwrap();
    assert!(c.removed.is_empty());
    assert!(c.kept[0].1.contains("Decky"));
    assert!(c.status[0].created_by_us, "still recorded as ours");
    // Decky goes away later: now it is removed.
    let c = flag.disable(false).unwrap();
    assert_eq!(c.removed.len(), 1);
}

#[test]
fn user_deleted_flag_is_forgotten_and_no_steam_is_an_error() {
    let e = env(false);
    let flag = DebugFlag::new(&e.home, &e.state);
    flag.enable().unwrap();
    fs::remove_file(e.native.join(DEBUG_FLAG_FILE)).unwrap();
    let c = flag.disable(false).unwrap();
    assert!(c.removed.is_empty());
    // If the user then creates it themselves, it is theirs.
    fs::write(e.native.join(DEBUG_FLAG_FILE), b"").unwrap();
    assert!(!flag.status().unwrap()[0].created_by_us);

    let empty = tempfile::tempdir().unwrap();
    let flag = DebugFlag::new(empty.path(), &empty.path().join("state"));
    assert!(flag.locations().is_empty());
    assert_eq!(flag.enable().unwrap_err().code(), "ENOTSUP");
}
