// SPDX-License-Identifier: GPL-2.0-or-later
//! Artwork: Steam file names, validation, ledger, backup of user files and restore on reset.

mod common;

use std::fs;

use bathys_steam::artwork::{ArtworkKind, ArtworkStore, MAX_ARTWORK_BYTES};
use common::*;

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

#[test]
fn set_and_reset_without_user_files() {
    let dir = tempfile::tempdir().unwrap();
    let grid = dir.path().join("grid");
    let store = ArtworkStore::new(&dir.path().join("state"));
    let out = store.set(&grid, 440, ArtworkKind::Grid, &png("a")).unwrap();
    assert_eq!(out.path, fs::canonicalize(&grid).unwrap().join("440p.png"));
    assert!(out.backed_up.is_empty());
    assert_eq!(fs::read(&out.path).unwrap(), png("a"));
    let entries = store.entries().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].file, "440p.png");

    for kind in ArtworkKind::ALL {
        if kind != ArtworkKind::Grid {
            store.set(&grid, 440, kind, &jpeg(kind.as_str())).unwrap();
        }
    }
    assert_eq!(names(&grid), ["440.jpg", "440_hero.jpg", "440_icon.jpg", "440_logo.jpg", "440p.png"]);

    for kind in ArtworkKind::ALL {
        let r = store.reset(&grid, 440, kind).unwrap();
        assert!(r.had_entry && r.removed.is_some());
    }
    assert!(names(&grid).is_empty());
    assert!(store.entries().unwrap().is_empty());
    // Resetting again is a no-op.
    let r = store.reset(&grid, 440, ArtworkKind::Grid).unwrap();
    assert!(!r.had_entry);
}

#[test]
fn user_files_are_backed_up_and_restored() {
    let dir = tempfile::tempdir().unwrap();
    let grid = dir.path().join("grid");
    fs::create_dir_all(&grid).unwrap();
    // The user already has a JPEG capsule and a PNG hero.
    fs::write(grid.join("620p.jpg"), jpeg("user-capsule")).unwrap();
    fs::write(grid.join("620_hero.png"), png("user-hero")).unwrap();
    let store = ArtworkStore::new(&dir.path().join("state"));

    // We set a PNG capsule: the user's JPEG must move away (Steam prefers .jpg over .png).
    let out = store.set(&grid, 620, ArtworkKind::Grid, &png("ours-1")).unwrap();
    assert_eq!(out.backed_up.len(), 1);
    assert!(out.backed_up[0].starts_with(store.backup_dir()));
    assert_eq!(fs::read(&out.backed_up[0]).unwrap(), jpeg("user-capsule"));
    assert_eq!(names(&grid), ["620_hero.png", "620p.png"]);

    // Replacing our own file (now as JPEG) does not create another backup and removes our PNG.
    let out = store.set(&grid, 620, ArtworkKind::Grid, &jpeg("ours-2")).unwrap();
    assert!(out.backed_up.is_empty());
    assert_eq!(names(&grid), ["620_hero.png", "620p.jpg"]);
    assert_eq!(fs::read(grid.join("620p.jpg")).unwrap(), jpeg("ours-2"));

    // Same-name overwrite of a user hero.
    store.set(&grid, 620, ArtworkKind::Hero, &png("ours-hero")).unwrap();
    assert_eq!(fs::read(grid.join("620_hero.png")).unwrap(), png("ours-hero"));

    // Reset restores the user's originals byte for byte.
    let r = store.reset(&grid, 620, ArtworkKind::Grid).unwrap();
    assert_eq!(r.removed, Some(fs::canonicalize(&grid).unwrap().join("620p.jpg")));
    assert_eq!(r.restored.len(), 1);
    assert_eq!(fs::read(grid.join("620p.jpg")).unwrap(), jpeg("user-capsule"));
    let r = store.reset(&grid, 620, ArtworkKind::Hero).unwrap();
    assert_eq!(r.restored.len(), 1);
    assert_eq!(fs::read(grid.join("620_hero.png")).unwrap(), png("user-hero"));
    assert_eq!(names(&grid), ["620_hero.png", "620p.jpg"]);
    assert!(store.entries().unwrap().is_empty());
}

#[test]
fn modified_files_are_never_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let grid = dir.path().join("grid");
    fs::create_dir_all(&grid).unwrap();
    fs::write(grid.join("10_logo.jpg"), jpeg("user-logo")).unwrap();
    let store = ArtworkStore::new(&dir.path().join("state"));
    store.set(&grid, 10, ArtworkKind::Logo, &png("ours")).unwrap();
    // The user (or another tool) replaces our file afterwards.
    fs::write(grid.join("10_logo.png"), png("user-replaced-ours")).unwrap();
    let r = store.reset(&grid, 10, ArtworkKind::Logo).unwrap();
    assert!(r.removed.is_none());
    assert!(r.left_modified.is_some());
    assert_eq!(fs::read(grid.join("10_logo.png")).unwrap(), png("user-replaced-ours"));
    // The earlier user JPEG has a free name and comes back.
    assert_eq!(fs::read(grid.join("10_logo.jpg")).unwrap(), jpeg("user-logo"));

    // A file we never wrote is not touched by reset.
    fs::write(grid.join("11p.png"), png("user-only")).unwrap();
    let r = store.reset(&grid, 11, ArtworkKind::Grid).unwrap();
    assert!(!r.had_entry);
    assert_eq!(fs::read(grid.join("11p.png")).unwrap(), png("user-only"));
}

#[test]
fn backup_kept_when_name_is_taken_again() {
    let dir = tempfile::tempdir().unwrap();
    let grid = dir.path().join("grid");
    fs::create_dir_all(&grid).unwrap();
    fs::write(grid.join("5.png"), png("user-wide")).unwrap();
    let store = ArtworkStore::new(&dir.path().join("state"));
    let out = store.set(&grid, 5, ArtworkKind::Wide, &jpeg("ours")).unwrap();
    let backup = out.backed_up[0].clone();
    // The user puts a new 5.png in place while ours (5.jpg) is active.
    fs::write(grid.join("5.png"), png("user-new")).unwrap();
    let r = store.reset(&grid, 5, ArtworkKind::Wide).unwrap();
    assert!(r.removed.is_some());
    assert_eq!(r.kept_backups, vec![backup.clone()]);
    assert_eq!(fs::read(grid.join("5.png")).unwrap(), png("user-new"));
    assert_eq!(fs::read(&backup).unwrap(), png("user-wide"), "old backup is kept, not deleted");
}

#[test]
fn invalid_images_write_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let grid = dir.path().join("grid");
    let store = ArtworkStore::new(&dir.path().join("state"));
    for bad in [b"GIF89a....".to_vec(), Vec::new(), b"<svg/>".to_vec()] {
        assert_eq!(store.set(&grid, 1, ArtworkKind::Icon, &bad).unwrap_err().code(), "EINVAL");
    }
    let mut big = png("x");
    big.resize(MAX_ARTWORK_BYTES + 1, 0);
    assert_eq!(store.set(&grid, 1, ArtworkKind::Icon, &big).unwrap_err().code(), "EINVAL");
    assert!(names(&grid).is_empty());
    assert!(!store.ledger_path().exists());
}

#[test]
fn corrupt_ledger_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let grid = dir.path().join("grid");
    let store = ArtworkStore::new(&dir.path().join("state"));
    fs::create_dir_all(store.ledger_path().parent().unwrap()).unwrap();
    fs::write(store.ledger_path(), b"{not json").unwrap();
    assert!(store.set(&grid, 1, ArtworkKind::Grid, &png("x")).is_err());
    assert!(names(&grid).is_empty());
}

#[tokio::test]
async fn facade_uses_current_users_grid_folder() {
    let env = fixture_env();
    let steam = env.steam();
    let w = steam.set_artwork(1091500, ArtworkKind::Hero, png("hero")).await.unwrap();
    assert_eq!(w.account_id, MAIN_ACCOUNT);
    assert!(!w.steam_running);
    let grid = env.user_config(MAIN_ACCOUNT).join("grid");
    assert_eq!(fs::read(grid.join("1091500_hero.png")).unwrap(), png("hero"));
    let json = serde_json::to_value(&w).unwrap();
    assert_eq!(json["format"], "png");
    assert_eq!(json["accountId"], MAIN_ACCOUNT);
    let r = steam.reset_artwork(1091500, ArtworkKind::Hero).await.unwrap();
    assert!(r.removed.is_some());
    assert!(!grid.join("1091500_hero.png").exists());
    assert_eq!(steam.set_artwork(1, ArtworkKind::Grid, b"nope".to_vec()).await.unwrap_err().code(), "EINVAL");
}
