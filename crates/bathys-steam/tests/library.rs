// SPDX-License-Identifier: GPL-2.0-or-later
//! Library folders, app manifests, play stats, users and the async facade, against the
//! synthetic Steam tree in `tests/fixtures`.

mod common;

use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use bathys_steam::library::{self, AppSummary};
use bathys_steam::paths::{self, InstallKind};
use bathys_steam::users;
use bathys_steam::{AppListOptions, Error, ShortcutSpec};
use common::*;
use serde_json::json;

#[test]
fn discovery_follows_symlinks() {
    let env = fixture_env();
    let roots = paths::discover_roots(&env.home);
    assert_eq!(roots.len(), 1);
    let root = &roots[0];
    assert_eq!(root.kind, InstallKind::Native);
    assert_eq!(root.path, fs::canonicalize(env.root()).unwrap());
    assert_eq!(
        root.aliases,
        vec![env.home.join(".steam/steam"), env.home.join(".steam/root"), env.home.join(".local/share/Steam")]
    );
    assert_eq!(root.registry_vdf(&env.home), env.home.join(".steam/registry.vdf"));
}

#[test]
fn flatpak_only_install() {
    let dir = tempfile::tempdir().unwrap();
    let fp = dir.path().join(".var/app/com.valvesoftware.Steam/data/Steam");
    fs::create_dir_all(fp.join("steamapps")).unwrap();
    let root = paths::discover(dir.path()).unwrap();
    assert_eq!(root.kind, InstallKind::Flatpak);
    assert!(paths::flatpak_installed(dir.path()));
}

#[test]
fn library_folders_and_apps() {
    let env = fixture_env();
    let root = paths::discover(&env.home).unwrap();
    let folders = library::library_folders(&root).unwrap();
    assert_eq!(folders.len(), 3, "{folders:?}");
    assert_eq!(folders[0].path, root.path);
    assert!(folders[0].available);
    assert!(folders[0].app_ids.contains(&1091500));
    assert_eq!(folders[1].path, env.lib2);
    assert_eq!(folders[1].label, "SD card");
    assert!(folders[1].available);
    assert!(!folders[2].available, "unplugged card");

    let apps = library::installed_apps(&root).unwrap();
    let ids: Vec<u32> = apps.iter().map(|a| a.appid).collect();
    // Sorted by name; the broken (999) and non-numeric manifests are skipped.
    assert_eq!(ids, vec![1091500, 70, 620, 413150, 228980]);
    let stardew = apps.iter().find(|a| a.appid == 413150).unwrap();
    assert_eq!(stardew.name, "Stardew Valley", "fully installed copy in lib2 wins over the stale one");
    assert_eq!(stardew.library_path, env.lib2);
    assert_eq!(stardew.install_path, Some(env.lib2.join("steamapps/common/Stardew Valley")));
    let portal = apps.iter().find(|a| a.appid == 620).unwrap();
    assert!(portal.is_fully_installed() && portal.is_updating(), "StateFlags 6 = installed + update required");
    let hl = apps.iter().find(|a| a.appid == 70).unwrap();
    assert!(!hl.is_fully_installed() && hl.is_updating(), "StateFlags 1026 = downloading");
    assert_eq!(hl.last_updated, None);
    let cp = apps.iter().find(|a| a.appid == 1091500).unwrap();
    assert_eq!(cp.build_id, Some(13000001));
    assert_eq!(cp.last_played, Some(1700100000));
    assert_eq!(cp.size_on_disk, Some(70_000_000_000));
}

#[test]
fn play_stats_and_list_shape() {
    let env = fixture_env();
    let root = paths::discover(&env.home).unwrap();
    let stats = library::play_stats(&root, MAIN_ACCOUNT).unwrap();
    assert_eq!(stats[&1091500].playtime_minutes, Some(5432));
    assert_eq!(stats[&1091500].last_played, Some(1700200000));
    assert_eq!(stats[&620].last_played, None, "0 means never");
    assert_eq!(stats[&RETROARCH_APPID].playtime_minutes, Some(42));
    assert!(library::play_stats(&root, 1).unwrap().is_empty());

    let apps = library::installed_apps(&root).unwrap();
    let all = library::summaries(&apps, &stats, false);
    let installed = library::summaries(&apps, &stats, true);
    assert_eq!(all.len(), 5);
    assert_eq!(installed.len(), 4, "Half-Life is still downloading");
    assert!(installed.iter().all(|a| a.installed && a.appid != 70));
    let cp: &AppSummary = all.iter().find(|a| a.appid == 1091500).unwrap();
    assert_eq!(
        serde_json::to_value(cp).unwrap(),
        json!({"appid": 1091500, "name": "Cyberpunk 2077", "installed": true, "sizeOnDisk": 70000000000u64,
               "lastPlayed": 1700200000, "playtimeMinutes": 5432})
    );
    let redist = all.iter().find(|a| a.appid == 228980).unwrap();
    assert_eq!(
        serde_json::to_value(redist).unwrap(),
        json!({"appid": 228980, "name": "Steamworks Common Redistributables", "installed": true, "sizeOnDisk": 236502009})
    );
}

#[test]
fn users_and_current_user() {
    let env = fixture_env();
    let root = paths::discover(&env.home).unwrap();
    let list = users::login_users(&root).unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].persona_name, "Deck \"Captain\" User");
    assert_eq!(list[0].account_id, MAIN_ACCOUNT);
    assert_eq!(list[1].account_id, SECOND_ACCOUNT);
    let ap = users::active_process(&root.registry_vdf(&env.home)).unwrap().unwrap();
    assert_eq!((ap.active_user, ap.pid), (SECOND_ACCOUNT, Some(4242)));
    assert_eq!(serde_json::to_value(&list[0]).unwrap()["steamid"], json!("76561198000000001"));
}

#[tokio::test]
async fn facade_current_user_respects_live_active_process() {
    let env = fixture_env();
    let steam = env.steam();
    // pid 4242 is not alive: the stale ActiveUser is ignored, MostRecent wins.
    let u = steam.current_user().await.unwrap().unwrap();
    assert_eq!(
        serde_json::to_value(&u).unwrap(),
        json!({"steamid": "76561198000000001", "persona": "Deck \"Captain\" User"})
    );
    assert_eq!(steam.current_account_id().await.unwrap(), MAIN_ACCOUNT);
    // Steam (pid 4242) is running with the second account logged in.
    fake_process(&env.proc, 4242, "steam", &["/home/deck/.local/share/Steam/ubuntu12_32/steam", "-gamepadui"], None, 1);
    let u = steam.current_login_user().await.unwrap().unwrap();
    assert_eq!(u.account_id, SECOND_ACCOUNT);
    assert!(steam.steam_running().await);
}

#[tokio::test]
async fn facade_apps_list_and_details() {
    let env = fixture_env();
    let steam = env.steam();
    // Add our Home shortcut: it must not show up in the default list.
    steam.upsert_shortcut(ShortcutSpec::home("/opt/b/bathys-overlay")).await.unwrap();

    let list = steam.apps_list(AppListOptions::default()).await.unwrap();
    let ids: Vec<u32> = list.iter().map(|a| a.appid).collect();
    assert_eq!(ids, vec![1091500, 70, 620, 413150, 228980, RETROARCH_APPID, OLD_GAME_APPID, LOOKALIKE_APPID]);
    let ra = list.iter().find(|a| a.appid == RETROARCH_APPID).unwrap();
    assert_eq!(
        serde_json::to_value(ra).unwrap(),
        json!({"appid": RETROARCH_APPID, "name": "RetroArch", "installed": true, "lastPlayed": 1700300000u64, "playtimeMinutes": 42})
    );
    let with_own = steam.apps_list(AppListOptions { include_own_shortcuts: true, ..Default::default() }).await.unwrap();
    assert_eq!(with_own.len(), 9);
    let only_steam = steam
        .apps_list(AppListOptions { installed_only: true, include_shortcuts: false, ..Default::default() })
        .await
        .unwrap();
    assert_eq!(only_steam.len(), 4);

    let d = steam.app_details(1091500).await.unwrap().unwrap();
    let install = fs::canonicalize(env.root()).unwrap().join("steamapps/common/Cyberpunk 2077");
    assert_eq!(
        serde_json::to_value(&d).unwrap(),
        json!({"appid": 1091500, "name": "Cyberpunk 2077", "installed": true, "installDir": install.to_str().unwrap(),
               "sizeOnDisk": 70000000000u64, "buildId": 13000001, "lastUpdated": 1700000500})
    );
    let s = steam.app_details(RETROARCH_APPID).await.unwrap().unwrap();
    assert_eq!(s.install_dir.as_deref(), Some("/usr/bin/"));
    assert!(steam.app_details(4).await.unwrap().is_none());
}

#[tokio::test]
async fn facade_current_app_and_launch() {
    let env = fixture_env();
    let steam = env.steam();
    assert!(steam.current_app().await.unwrap().is_none());
    fake_process(
        &env.proc,
        300,
        "reaper",
        &["/x/ubuntu12_32/reaper", "SteamLaunch", "AppId=1091500", "--", "/x/game"],
        None,
        100,
    );
    let cur = steam.current_app().await.unwrap().unwrap();
    assert_eq!(serde_json::to_value(&cur).unwrap(), json!({"appid": 1091500, "name": "Cyberpunk 2077"}));
    let id = RETROARCH_APPID.to_string();
    let arg = format!("AppId={id}");
    fake_process(&env.proc, 400, "reaper", &["/x/reaper", "SteamLaunch", &arg, "--", "/usr/bin/retroarch"], None, 200);
    assert_eq!(steam.current_app().await.unwrap().unwrap().name, "RetroArch", "newest launch wins");

    let cmd = steam.launch(RETROARCH_APPID).await.unwrap();
    assert_eq!(cmd.program, PathBuf::from("/usr/bin/steam"));
    let url = format!("steam://rungameid/{}", (u64::from(RETROARCH_APPID) << 32) | 0x0200_0000);
    assert_eq!(cmd.args, vec![OsString::from(&url)]);
    steam.launch(620).await.unwrap();
    let calls = env.runner.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].args, vec![OsString::from("steam://rungameid/620")]);
    assert_eq!(steam.launch(0).await.unwrap_err().code(), "EINVAL");
}

#[tokio::test]
async fn facade_without_steam() {
    let dir = tempfile::tempdir().unwrap();
    let steam = bathys_steam::Steam::new(bathys_steam::SteamConfig {
        proc_root: dir.path().join("proc"),
        proc_uid: None,
        ..bathys_steam::SteamConfig::new(dir.path(), dir.path().join("state"))
    });
    let e = steam.apps_list(AppListOptions::default()).await.unwrap_err();
    assert!(matches!(e, Error::SteamNotFound));
    assert_eq!(e.code(), "ENOTSUP");
    assert!(matches!(steam.current_user().await, Err(Error::SteamNotFound)));
    assert!(steam.current_app().await.unwrap().is_none());
}
