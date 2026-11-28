// SPDX-License-Identifier: GPL-2.0-or-later
//! Running-game detection against a fake /proc tree, plus a smoke test on the real /proc.

mod common;

use bathys_steam::running::{DetectionSource, ProcScanner};
use bathys_steam::shortcuts::shortcut_game_id;
use common::*;

#[test]
fn fake_proc_tree() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let scan = ProcScanner::new(p);
    assert!(scan.current_game().is_none());
    assert!(!scan.steam_running());

    // Steam itself, and its web helper with a Steam app id in its environment (ignored).
    fake_process(
        p,
        100,
        "steam",
        &["/home/deck/.local/share/Steam/ubuntu12_32/steam", "-gamepadui"],
        Some(&["HOME=/home/deck"]),
        10,
    );
    fake_process(p, 101, "steamwebhelper", &["./steamwebhelper"], Some(&["SteamAppId=7"]), 11);
    assert!(scan.steam_running());
    assert_eq!(scan.steam_pid(), Some(100));
    assert!(scan.current_game().is_none());

    // A game started through the reaper, with a child that has the env vars.
    fake_process(
        p,
        200,
        "reaper",
        &[
            "/home/deck/.local/share/Steam/ubuntu12_32/reaper",
            "SteamLaunch",
            "AppId=1091500",
            "--",
            "/x/steam-launch-wrapper",
            "--",
            "/x/game",
        ],
        None,
        500,
    );
    fake_process(p, 201, "game.exe", &["Z:\\game.exe"], Some(&["SteamAppId=1091500", "SteamGameId=1091500"]), 510);
    let g = scan.current_game().unwrap();
    assert_eq!((g.appid, g.pid, g.source), (1091500, 200, DetectionSource::Reaper));

    // A reaper whose AppId comes after "--" does not count.
    fake_process(p, 250, "reaper", &["/x/reaper", "SteamLaunch", "--", "AppId=9"], None, 9000);
    assert_eq!(scan.current_game().unwrap().appid, 1091500);

    // A newer shortcut launch wins.
    let arg = format!("AppId={RETROARCH_APPID}");
    fake_process(p, 300, "reaper", &["/x/reaper", "SteamLaunch", &arg, "--", "/usr/bin/retroarch"], None, 900);
    let g = scan.current_game().unwrap();
    assert_eq!((g.appid, g.source), (RETROARCH_APPID, DetectionSource::Reaper));
    let all = scan.running_games();
    assert_eq!(all.iter().filter(|g| g.source == DetectionSource::Reaper).count(), 2);
    assert!(all.iter().any(|g| g.source == DetectionSource::Environment && g.appid == 1091500));
}

#[test]
fn cgroup_and_environment_fallbacks() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    let scan = ProcScanner::new(p);
    // Only environment: a shortcut's 64-bit game id.
    let gid = format!("SteamGameId={}", shortcut_game_id(OLD_GAME_APPID));
    fake_process(p, 10, "game.sh", &["/opt/old/game.sh"], Some(&["A=b", &gid]), 50);
    let g = scan.current_game().unwrap();
    assert_eq!((g.appid, g.source), (OLD_GAME_APPID, DetectionSource::Environment));
    // A cgroup scope beats the environment.
    fake_process(p, 20, "hl2_linux", &["./hl2_linux"], None, 40);
    fake_cgroup(p, 20, "0::/user.slice/user-1000.slice/user@1000.service/app.slice/app-steam-app620-19.scope\n");
    let g = scan.current_game().unwrap();
    assert_eq!((g.appid, g.source), (620, DetectionSource::Cgroup));
    // Garbage entries are ignored.
    std::fs::create_dir_all(p.join("notapid")).unwrap();
    std::fs::create_dir_all(p.join("77")).unwrap();
    std::fs::write(p.join("77/stat"), "garbage").unwrap();
    assert_eq!(scan.current_game().unwrap().appid, 620);
}

#[test]
fn real_proc_smoke() {
    // The real /proc must scan without errors; this test process is visible and not a game.
    let scan = ProcScanner::system();
    let me = std::process::id();
    assert!(scan.pids().contains(&me));
    assert!(scan.stat(me).is_some());
    assert!(scan.cmdline(me).unwrap()[0].contains("running"));
    let _ = scan.running_games();
}
