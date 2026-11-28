// SPDX-License-Identifier: GPL-2.0-or-later
//! Inputs designed to break things: random and hostile VDF bytes, a hostile DevTools HTTP
//! server, symlinks in Steam directories, unsafe paths in Steam's own files, placeholder users,
//! and writes that race or get cancelled.

mod common;

use std::fs;
use std::os::unix::fs::symlink;
use std::path::Path;
use std::time::Duration;

use bathys_steam::artwork::{ArtworkKind, ArtworkStore};
use bathys_steam::cdp::{list_targets, CdpEndpoint, CdpError};
use bathys_steam::library;
use bathys_steam::paths::{InstallKind, SteamRoot};
use bathys_steam::shortcuts::{upsert_owned_shortcut, ShortcutSpec, ShortcutsFile};
use bathys_steam::users;
use bathys_steam::vdf::{binary, text};
use common::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// xorshift64*: deterministic pseudo-random bytes without a dependency.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn bytes(&mut self, n: usize, alphabet: &[u8]) -> Vec<u8> {
        (0..n).map(|_| alphabet[(self.next() % alphabet.len() as u64) as usize]).collect()
    }
}

#[test]
fn parsers_never_panic_on_random_input() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    // Binary: bytes biased towards type bytes, NULs and short strings.
    let bin_alphabet: Vec<u8> = (0u8..=0x0c).chain(*b"ab01").collect();
    let fixture = fs::read(fixtures().join("home/.local/share/Steam/userdata/39734273/config/shortcuts.vdf")).unwrap();
    for i in 0..4000 {
        let mut data = if i % 2 == 0 {
            let n = (rng.next() % 64) as usize;
            rng.bytes(n, &bin_alphabet)
        } else {
            // Mutate the real-looking fixture: flip, truncate or splice.
            let mut d = fixture.clone();
            let at = (rng.next() as usize) % d.len();
            match rng.next() % 3 {
                0 => d[at] ^= (rng.next() as u8) | 1,
                1 => d.truncate(at),
                _ => {
                    let extra = rng.bytes(4, &bin_alphabet);
                    d.splice(at..at, extra).for_each(drop);
                }
            }
            d
        };
        if let Ok(doc) = binary::Document::parse(&data) {
            // Whatever parses must serialize back to the same bytes.
            assert_eq!(doc.to_bytes(), data);
        }
        let _ = ShortcutsFile::from_bytes(&data).map(|f| f.list());
        data.clear();
    }
    // Text: quotes, braces, escapes, comments, conditionals.
    let txt_alphabet = b"\"{}[]\\/ \n\tab$!|#";
    for _ in 0..4000 {
        let n = (rng.next() % 80) as usize;
        let data = rng.bytes(n, txt_alphabet);
        let s = String::from_utf8(data).unwrap();
        if let Ok(obj) = text::parse(&s) {
            assert_eq!(text::parse(&text::to_string(&obj)).unwrap(), obj, "round trip of {s:?}");
        }
    }
}

#[test]
fn deep_nesting_is_rejected_not_overflowing() {
    let deep = "\"k\"{".repeat(100_000);
    assert!(text::parse(&deep).unwrap_err().message.contains("too deep"));
    let mut bin = Vec::new();
    for _ in 0..100_000 {
        bin.extend_from_slice(b"\x00k\x00");
    }
    assert!(binary::Document::parse(&bin).unwrap_err().message.contains("too deep"));
}

/// One-shot HTTP server writing `response` verbatim.
async fn serve(response: Vec<u8>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let mut req = [0u8; 2048];
        let _ = s.read(&mut req).await;
        let _ = s.write_all(&response).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
    });
    port
}

#[tokio::test]
async fn hostile_devtools_http_responses() {
    let ep = |port| CdpEndpoint::localhost(port);
    let t = Duration::from_secs(2);
    // A chunk size that overflows usize arithmetic after a first chunk.
    let port = serve(
        b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\n[\r\nffffffffffffffff\r\n]\r\n0\r\n\r\n".to_vec(),
    )
    .await;
    assert!(matches!(list_targets(&ep(port), t).await, Err(CdpError::InvalidResponse(_))));
    // A chunk size that is not hex.
    let port = serve(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n".to_vec()).await;
    assert!(matches!(list_targets(&ep(port), t).await, Err(CdpError::InvalidResponse(_))));
    // An endless header.
    let mut endless = b"HTTP/1.1 200 OK\r\nX: ".to_vec();
    endless.resize(200_000, b'a');
    let port = serve(endless).await;
    assert!(matches!(list_targets(&ep(port), t).await, Err(CdpError::InvalidResponse(_))));
    // Valid HTTP, not JSON / wrong JSON shape / non-200.
    let port = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc".to_vec()).await;
    assert!(matches!(list_targets(&ep(port), t).await, Err(CdpError::InvalidResponse(_))));
    let port = serve(b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\n\r\n{\"id\":\"x\"}  ".to_vec()).await;
    assert!(matches!(list_targets(&ep(port), t).await, Err(CdpError::InvalidResponse(_))));
    let port = serve(b"HTTP/1.1 500 Oops\r\nContent-Length: 0\r\n\r\n".to_vec()).await;
    assert!(matches!(list_targets(&ep(port), t).await, Err(CdpError::HttpStatus { status: 500, .. })));
    // A server that accepts and never answers: the timeout applies.
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        let (_s, _) = l.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(10)).await;
    });
    assert!(matches!(list_targets(&ep(port), Duration::from_millis(300)).await, Err(CdpError::Timeout(_))));
}

#[test]
fn symlinked_shortcuts_file_is_updated_through_the_link() {
    let dir = tempfile::tempdir().unwrap();
    let real_dir = dir.path().join("synced");
    fs::create_dir_all(&real_dir).unwrap();
    let real = real_dir.join("shortcuts.vdf");
    fs::copy(fixtures().join("home/.local/share/Steam/userdata/39734273/config/shortcuts.vdf"), &real).unwrap();
    let cfg = dir.path().join("userdata/5/config");
    fs::create_dir_all(&cfg).unwrap();
    let link = cfg.join("shortcuts.vdf");
    symlink(&real, &link).unwrap();

    let w = upsert_owned_shortcut(&link, &ShortcutSpec::home("/opt/b/bathys-overlay"), false).unwrap();
    assert!(w.created);
    assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink(), "the link must survive");
    assert!(ShortcutsFile::load(&real).unwrap().find_owned("home").is_some(), "the target was updated");
}

#[test]
fn artwork_never_deletes_a_user_file_backup() {
    let dir = tempfile::tempdir().unwrap();
    let grid = dir.path().join("grid");
    fs::create_dir_all(&grid).unwrap();
    let store = ArtworkStore::new(&dir.path().join("state"));
    fs::write(grid.join("10p.png"), png("original-user")).unwrap();
    store.set(&grid, 10, ArtworkKind::Grid, &png("ours-1")).unwrap();
    // The user replaces our file with a second image of their own; we set ours again.
    fs::write(grid.join("10p.png"), png("second-user")).unwrap();
    store.set(&grid, 10, ArtworkKind::Grid, &png("ours-2")).unwrap();
    let backups: Vec<Vec<u8>> = walk(store.backup_dir()).iter().map(|p| fs::read(p).unwrap()).collect();
    assert!(backups.contains(&png("original-user")), "the first user file must not be deleted");
    assert!(backups.contains(&png("second-user")));
    // Reset puts back the newest user file and keeps the older one in the backup folder.
    let r = store.reset(&grid, 10, ArtworkKind::Grid).unwrap();
    assert_eq!(fs::read(grid.join("10p.png")).unwrap(), png("second-user"));
    assert_eq!(r.restored.len(), 1);
    assert_eq!(r.kept_backups.len(), 1);
    assert_eq!(fs::read(&r.kept_backups[0]).unwrap(), png("original-user"));
}

#[test]
fn artwork_moves_a_dangling_user_symlink_aside_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let grid = dir.path().join("grid");
    fs::create_dir_all(&grid).unwrap();
    symlink(dir.path().join("gone.png"), grid.join("10_hero.png")).unwrap();
    let store = ArtworkStore::new(&dir.path().join("state"));
    let out = store.set(&grid, 10, ArtworkKind::Hero, &png("ours")).unwrap();
    assert_eq!(out.backed_up.len(), 1, "the user's (dangling) link is backed up, not overwritten");
    assert_eq!(fs::read(grid.join("10_hero.png")).unwrap(), png("ours"));
    store.reset(&grid, 10, ArtworkKind::Hero).unwrap();
    let restored = fs::symlink_metadata(grid.join("10_hero.png")).unwrap();
    assert!(restored.file_type().is_symlink());
}

#[test]
fn artwork_follows_a_symlinked_grid_dir_and_rejects_app_zero() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real-grid");
    fs::create_dir_all(&real).unwrap();
    let grid = dir.path().join("grid");
    symlink(&real, &grid).unwrap();
    let store = ArtworkStore::new(&dir.path().join("state"));
    store.set(&grid, 10, ArtworkKind::Logo, &png("x")).unwrap();
    assert!(real.join("10_logo.png").is_file());
    // The ledger is keyed by the canonical folder, so resetting through either path works.
    assert!(store.reset(&real, 10, ArtworkKind::Logo).unwrap().removed.is_some());
    assert_eq!(store.set(&grid, 0, ArtworkKind::Logo, &png("x")).unwrap_err().code(), "EINVAL");
}

fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

#[test]
fn placeholder_login_user_is_not_current() {
    // Bazzite's steam-tweaks seeds loginusers.vdf with a placeholder (AccountName only) so that
    // Steam runs its first-run setup.
    let doc =
        text::parse("\"users\"\n{\n\t\"76561202255233022\"\n\t{\n\t\t\"AccountName\"\t\t\"bazzite-setup\"\n\t}\n}\n")
            .unwrap();
    let list = users::parse_login_users(&doc);
    assert_eq!(list.len(), 1, "it is still listed");
    assert!(users::pick_current_user(&list, None).is_none(), "but never picked as the current user");
    // With a real user next to it, the real one wins even without MostRecent.
    let doc = text::parse(
        "\"users\" { \"76561202255233022\" { \"AccountName\" \"bazzite-setup\" } \
         \"76561198000000001\" { \"PersonaName\" \"A\" \"Timestamp\" \"5\" } }",
    )
    .unwrap();
    let list = users::parse_login_users(&doc);
    assert_eq!(users::pick_current_user(&list, None).unwrap().persona_name, "A");
}

#[test]
fn unsafe_paths_in_steam_files_are_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Steam");
    let apps = root.join("steamapps");
    fs::create_dir_all(&apps).unwrap();
    fs::write(
        apps.join("libraryfolders.vdf"),
        "\"libraryfolders\" { \"0\" { \"path\" \"relative/lib\" } \"1\" { \"path\" \"\" } }",
    )
    .unwrap();
    let cwd_lib = std::env::current_dir().unwrap().join("relative/lib");
    assert!(!cwd_lib.exists());
    for (id, installdir) in [(1u32, "../../../../etc"), (2, "/etc"), (3, ""), (4, "Good Game")] {
        fs::write(
            apps.join(format!("appmanifest_{id}.acf")),
            format!("\"AppState\" {{ \"appid\" \"{id}\" \"name\" \"G{id}\" \"StateFlags\" \"4\" \"installdir\" \"{installdir}\" }}"),
        )
        .unwrap();
    }
    let root = SteamRoot::at(&root, InstallKind::Native);
    let folders = library::library_folders(&root).unwrap();
    assert_eq!(folders.len(), 1, "relative and empty library paths are ignored: {folders:?}");
    let apps = library::installed_apps(&root).unwrap();
    assert_eq!(apps.len(), 4);
    for a in &apps {
        let details = bathys_steam::AppDetails::from(a);
        if a.appid == 4 {
            assert_eq!(details.install_dir.unwrap(), root.path.join("steamapps/common/Good Game").to_string_lossy());
        } else {
            assert!(a.install_path.is_none(), "{a:?}");
            assert!(details.install_dir.is_none());
        }
    }
}

#[test]
fn oversized_manifest_is_skipped() {
    let dir = tempfile::tempdir().unwrap();
    let apps = dir.path().join("steamapps");
    fs::create_dir_all(&apps).unwrap();
    let mut big = String::from("\"AppState\" { \"appid\" \"7\" \"name\" \"Big\" \"pad\" \"");
    big.push_str(&"x".repeat(library::MAX_MANIFEST_BYTES as usize));
    big.push_str("\" }");
    fs::write(apps.join("appmanifest_7.acf"), big).unwrap();
    fs::write(apps.join("appmanifest_8.acf"), "\"AppState\" { \"appid\" \"8\" \"name\" \"Small\" }").unwrap();
    let found = library::scan_library(dir.path()).unwrap();
    assert_eq!(found.iter().map(|a| a.appid).collect::<Vec<_>>(), vec![8]);
}

#[test]
fn decky_user_unit_counts_as_installed() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let sys = dir.path().join("sys");
    fs::create_dir_all(home.join(".config/systemd/user")).unwrap();
    fs::create_dir_all(&sys).unwrap();
    assert!(!bathys_steam::cdp::flag::decky_installed(&home, &sys));
    fs::write(home.join(".config/systemd/user/plugin_loader.service"), "[Unit]\n").unwrap();
    assert!(bathys_steam::cdp::flag::decky_installed(&home, &sys));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelled_writes_stay_serialized() {
    // Callers time out and drop futures (hostd's broker does after 5 s). The blocking write must
    // keep the lock until it has finished, or two read-modify-write cycles of shortcuts.vdf
    // interleave and one update is lost.
    let env = fixture_env();
    let steam = env.steam();
    let n = 24;
    for i in 0..n {
        let spec =
            ShortcutSpec { key: format!("k{i}"), app_name: format!("App {i}"), ..ShortcutSpec::home("/opt/b/x") };
        let s = steam.clone();
        // Polled once (takes the lock, starts the blocking work), then dropped.
        let _ = tokio::time::timeout(Duration::ZERO, s.upsert_shortcut(spec)).await;
    }
    let path = env.user_config(MAIN_ACCOUNT).join("shortcuts.vdf");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let ours = loop {
        // A real (not cancelled) write queues behind the abandoned ones.
        let spec = ShortcutSpec { key: "last".into(), app_name: "Last".into(), ..ShortcutSpec::home("/opt/b/x") };
        steam.upsert_shortcut(spec).await.unwrap();
        let ours = ShortcutsFile::load(&path).unwrap().list().into_iter().filter(|s| s.is_ours()).count();
        if ours == n + 1 || std::time::Instant::now() > deadline {
            break ours;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(ours, n + 1, "an update was lost");
}

#[tokio::test]
async fn facade_rejects_app_zero_and_hides_home_from_current_app() {
    let env = fixture_env();
    let steam = env.steam();
    assert_eq!(steam.set_artwork(0, ArtworkKind::Grid, png("x")).await.unwrap_err().code(), "EINVAL");
    assert_eq!(steam.reset_artwork(0, ArtworkKind::Grid).await.unwrap_err().code(), "EINVAL");
    assert_eq!(steam.launch(0).await.unwrap_err().code(), "EINVAL");

    // Fixture registry.vdf names account 11345 with pid 4242; that pid is not alive here, so the
    // MostRecent user (39734273) is current.
    let w = steam.upsert_shortcut(ShortcutSpec::home("/opt/b/bathys-overlay")).await.unwrap();
    let home_id = w.appid.to_string();
    fake_process(
        &env.proc,
        300,
        "reaper",
        &["reaper", "SteamLaunch", &format!("AppId={home_id}"), "--", "x"],
        None,
        900,
    );
    assert_eq!(steam.running_games().await.unwrap()[0].appid, w.appid, "running_games is unfiltered");
    assert!(steam.current_app().await.unwrap().is_none(), "the Home app is not a game");
    // A real game started from Home is reported.
    fake_process(&env.proc, 310, "reaper", &["reaper", "SteamLaunch", "AppId=620", "--", "portal2"], None, 800);
    let cur = steam.current_app().await.unwrap().unwrap();
    assert_eq!(cur.appid, 620);
    assert_eq!(cur.name, "Portal 2");
}

#[test]
fn our_shortcut_with_an_invalid_stored_appid_is_repaired() {
    use bathys_steam::shortcuts::is_shortcut_appid;
    use bathys_steam::vdf::binary::{Document, Map, Value};
    for bad in [0i32, 1234] {
        let mut doc = Document::empty_shortcuts();
        let mut m = Map::new();
        m.push("appid", Value::Int32(bad));
        m.push("AppName", Value::string("Bathysphere"));
        m.push("Exe", Value::string("\"/opt/b/bathys-overlay\""));
        m.push("LaunchOptions", Value::string("--mode home --bathys-shortcut=home"));
        doc.root.get_map_mut("shortcuts").unwrap().push("0", Value::Map(m));
        let mut f = ShortcutsFile::from_bytes(&doc.to_bytes()).unwrap();
        let up = f.upsert_owned(&ShortcutSpec::home("/opt/b/bathys-overlay")).unwrap();
        assert!(!up.created && up.changed);
        assert!(is_shortcut_appid(up.appid));
        let ours = f.find_owned("home").unwrap();
        assert!(ours.appid_stored);
        assert_eq!(ours.appid, up.appid, "the stored id is the one reported");
        let entry = f.document().root.get_map("shortcuts").unwrap().get_map("0").unwrap();
        assert_eq!(entry.entries.iter().filter(|e| e.key.eq_ignore_ascii_case(b"appid")).count(), 1);
    }
}

#[test]
fn shortcuts_file_whose_root_is_not_a_map_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shortcuts.vdf");
    let bytes = b"\x01shortcuts\x00oops\x00\x08".to_vec();
    fs::write(&path, &bytes).unwrap();
    let e = upsert_owned_shortcut(&path, &ShortcutSpec::home("/opt/b/x"), false).unwrap_err();
    assert!(e.to_string().contains("not a map"), "{e}");
    assert_eq!(fs::read(&path).unwrap(), bytes);
}

#[test]
fn looping_and_dangling_steam_symlinks_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let h = dir.path();
    fs::create_dir_all(h.join(".steam")).unwrap();
    symlink(h.join(".steam/steam"), h.join(".steam/steam")).unwrap(); // ELOOP
    symlink(h.join("nowhere"), h.join(".steam/root")).unwrap(); // dangling
    assert!(bathys_steam::paths::discover(h).is_none());
    fs::create_dir_all(h.join(".local/share/Steam/steamapps")).unwrap();
    let root = bathys_steam::paths::discover(h).unwrap();
    assert_eq!(root.path, fs::canonicalize(h.join(".local/share/Steam")).unwrap());
    let flag = bathys_steam::cdp::flag::DebugFlag::new(h, &h.join("state"));
    assert_eq!(flag.locations().len(), 1);
    assert_eq!(flag.locations()[0].dir, root.path);
}

#[tokio::test]
async fn registry_pid_reused_by_another_process_is_not_trusted() {
    let env = fixture_env();
    let steam = env.steam();
    // registry.vdf says account 11345 is logged in to the Steam client with pid 4242, but Steam
    // has exited and pid 4242 now belongs to a shell.
    fake_process(&env.proc, 4242, "bash", &["/usr/bin/bash"], None, 1);
    assert_eq!(steam.current_account_id().await.unwrap(), MAIN_ACCOUNT, "MostRecent decides");
    assert!(!steam.steam_running().await);
}

#[test]
fn nul_bytes_in_any_shortcut_field_are_rejected() {
    use std::path::PathBuf;
    let base = ShortcutSpec::home("/opt/b/bathys-overlay");
    let bad = [
        ShortcutSpec { exe: PathBuf::from("/opt/b\0/x"), ..base.clone() },
        ShortcutSpec { start_dir: Some(PathBuf::from("/opt\0")), ..base.clone() },
        ShortcutSpec { icon: Some(PathBuf::from("/i\0.png")), ..base.clone() },
        ShortcutSpec { tags: vec!["a\0b".into()], ..base.clone() },
        ShortcutSpec { app_name: "A\0".into(), ..base.clone() },
        ShortcutSpec { launch_options: "--x\0".into(), ..base.clone() },
    ];
    let original = fs::read(fixtures().join("home/.local/share/Steam/userdata/39734273/config/shortcuts.vdf")).unwrap();
    for spec in bad {
        let mut f = ShortcutsFile::from_bytes(&original).unwrap();
        assert_eq!(f.upsert_owned(&spec).unwrap_err().code(), "EINVAL", "{spec:?}");
        assert_eq!(f.to_bytes(), original, "nothing changed for {spec:?}");
    }
}
