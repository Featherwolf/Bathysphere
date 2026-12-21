// SPDX-License-Identifier: GPL-2.0-or-later
//! M3's L0 broker methods through a running host and the real broker (authorization, params,
//! limits): `steam.apps.*` over a copy of bathys-steam's fixture Steam root, the app ctx of a game
//! page or menu, `steam.user.current`, `steam.gamefiles.*` confinement, `fs.home.*` and `fs.system.*` (exact manifest paths, symlinks
//! refused, the world-readable rule), launch options from `localconfig.vdf` without the shim and
//! through a fake shim link (read back, refused while the app runs), running-app events from a
//! fake `/proc`, `session.env.read` and `systemd.user.units` against a fake user manager, the
//! debug flag following `layers.l2`, and the `health` parts.

mod harness;

use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bathys_hostd::events::{Event, Received};
use bathys_hostd::steam::session::FakeUserSession;
use bathys_hostd::steam::shim::{FakeShimLink, ShimRequest};
use bathys_hostd::testing::call_ctx;
use bathys_hostd::types::{AppId, CallCtx, ErrorCode, Permission, RpcError};
use bathys_proto::layers::LayerState;
use bathys_proto::rpc::broker::UnitState;
use bathys_proto::rpc::HostEvent;
use bathys_proto::shim::InternalOp;
use harness::{Harness, HarnessBuilder};
use serde_json::{json, Value};

const ID: &str = "io.example.steam.l0";

fn manifest(extra: Value) -> String {
    harness::manifest(ID, extra).to_string()
}

async fn call(h: &Harness, c: &CallCtx, method: &str, p: Value) -> Result<Value, RpcError> {
    h.ctx().svc().broker.call(c, method, &p).await
}

fn code(r: Result<Value, RpcError>) -> ErrorCode {
    r.expect_err("must fail").code
}

/// `<proc>/<pid>` with `stat` (start time in ticks), `cmdline` and an optional `environ`.
fn fake_process(proc: &Path, pid: u32, comm: &str, environ: Option<&[&str]>, start_ticks: u64) {
    let d = proc.join(pid.to_string());
    fs::create_dir_all(&d).unwrap();
    fs::write(
        d.join("stat"),
        format!("{pid} ({comm}) S 1 {pid} {pid} 0 -1 4194560 0 0 0 0 0 0 0 0 20 0 1 0 {start_ticks} 0 0\n"),
    )
    .unwrap();
    fs::write(d.join("cmdline"), format!("/usr/bin/{comm}\0")).unwrap();
    if let Some(env) = environ {
        let mut e = env.join("\0");
        e.push('\0');
        fs::write(d.join("environ"), e).unwrap();
    }
}

fn steam_root(h: &Harness) -> std::path::PathBuf {
    h.steam.as_ref().expect("fake steam").root.clone()
}

async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..100 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("timed out waiting for {what}");
}

fn ids(v: &Value) -> Vec<u64> {
    v.as_array().unwrap().iter().map(|a| a["appid"].as_u64().unwrap()).collect()
}

#[tokio::test]
async fn library_details_user_and_shortcuts() {
    let h = HarnessBuilder::new().fake_steam().start().await;
    let m = manifest(json!({"permissions": ["steam.apps.read", "steam.user.read", "steam.shortcuts.read"]}));
    let plain = call_ctx(&m, &[Permission::SteamAppsRead, Permission::SteamUserRead]);
    let with_shortcuts = call_ctx(&m, &[Permission::SteamAppsRead, Permission::SteamShortcutsRead]);

    let all = call(&h, &plain, "steam.apps.list", json!({})).await.unwrap();
    let all_ids = ids(&all);
    for appid in [620, 1091500, 228980] {
        assert!(all_ids.contains(&appid), "{appid} listed: {all_ids:?}");
    }
    assert!(!all_ids.contains(&999), "a truncated manifest is skipped");
    assert!(!all_ids.contains(&3_985_023_816), "no shortcuts without steam.shortcuts.read");
    let portal = all.as_array().unwrap().iter().find(|a| a["appid"] == 620).unwrap();
    assert_eq!(portal["name"], "Portal 2");

    let installed = ids(&call(&h, &plain, "steam.apps.list", json!({"installedOnly": true})).await.unwrap());
    assert!(installed.contains(&1091500));
    assert!(!installed.contains(&70), "StateFlags 1026 is not installed");

    let with = ids(&call(&h, &with_shortcuts, "steam.apps.list", json!({})).await.unwrap());
    assert!(with.contains(&3_985_023_816), "RetroArch shortcut listed with the permission: {with:?}");

    let d = call(&h, &plain, "steam.apps.details", json!({"appid": 620})).await.unwrap();
    assert_eq!(d["name"], "Portal 2");
    assert_eq!(d["installDir"], "Portal 2");
    assert_eq!(d["isShortcut"], false);
    assert!(d.get("shortcut").is_none(), "no shortcut fields for a Steam app");
    let sd = call(&h, &plain, "steam.apps.details", json!({"appid": 3_985_023_816u64})).await.unwrap();
    assert_eq!(sd["isShortcut"], true);
    assert!(sd.get("shortcut").is_none(), "shortcut fields need steam.shortcuts.read");
    let sd = call(&h, &with_shortcuts, "steam.apps.details", json!({"appid": 3_985_023_816u64})).await.unwrap();
    assert!(sd.get("shortcut").is_some(), "shortcut fields with steam.shortcuts.read: {sd}");
    assert_eq!(code(call(&h, &plain, "steam.apps.details", json!({"appid": 9})).await), ErrorCode::Enoent);

    let u = call(&h, &plain, "steam.user.current", json!({})).await.unwrap();
    assert_eq!(u["steamid"], "76561198000000001");
    assert_eq!(u["persona"], "Deck \"Captain\" User");
    assert_eq!(call(&h, &plain, "steam.apps.current", json!({})).await.unwrap(), Value::Null);

    // Fail closed before M3: no grant, unknown field.
    let none = call_ctx(&m, &[]);
    assert_eq!(code(call(&h, &none, "steam.apps.list", json!({})).await), ErrorCode::Eperm);
    assert_eq!(code(call(&h, &plain, "steam.apps.list", json!({"x": 1})).await), ErrorCode::Einval);
    h.shutdown().await;
}

#[tokio::test]
async fn the_app_ctx_of_a_game_page_or_menu() {
    let h = HarnessBuilder::new().fake_steam().start().await;
    let steam = &h.ctx().svc().steam;
    let ctx = |c: bathys_hostd::types::AppCtx| serde_json::to_value(c).unwrap();
    let portal = json!({"appid": 620, "name": "Portal 2", "isShortcut": false, "installed": true});
    assert_eq!(ctx(steam.app_ctx(AppId(620)).await.unwrap()), portal);
    // Steam shows the page of every game in the library: one never installed here has no manifest.
    let dota = json!({"appid": 570, "name": "", "isShortcut": false, "installed": false});
    assert_eq!(ctx(steam.app_ctx(AppId(570)).await.unwrap()), dota);
    assert_eq!(ctx(steam.app_ctx(AppId(3_985_023_816)).await.unwrap())["isShortcut"], true);
    // A shortcut Steam does not know stays unknown.
    assert_eq!(steam.app_ctx(AppId(0x8000_0001)).await.unwrap_err().code, ErrorCode::Enoent);
    h.shutdown().await;
}

#[tokio::test]
async fn gamefiles_stay_below_the_root() {
    let h = HarnessBuilder::new().fake_steam().start().await;
    let install = steam_root(&h).join("steamapps/common/Portal 2");
    fs::create_dir_all(install.join("portal2/cfg")).unwrap();
    fs::write(install.join("portal2/cfg/config.cfg"), "abcdefgh").unwrap();
    fs::write(install.join("portal2/cfg/other.txt"), "x").unwrap();
    fs::write(install.join("bin.dll"), "MZ not really").unwrap();
    symlink("/etc/hostname", install.join("link.cfg")).unwrap();
    symlink("/etc", install.join("etc")).unwrap();
    let m = manifest(json!({"permissions": ["steam.gamefiles.read"]}));
    let c = call_ctx(&m, &[Permission::SteamGamefilesRead]);

    let found = call(&h, &c, "steam.gamefiles.find", json!({"appid": 620, "root": "install", "names": ["*.cfg"]}))
        .await
        .unwrap();
    assert_eq!(found["files"], json!([{"path": "portal2/cfg/config.cfg", "size": 8}]), "the link is not listed");
    assert_eq!(found["truncated"], false);
    let st = call(
        &h,
        &c,
        "steam.gamefiles.stat",
        json!({"appid": 620, "root": "install", "path": "portal2/cfg/config.cfg"}),
    )
    .await
    .unwrap();
    assert_eq!(st["size"], 8);
    assert_eq!(st["dir"], false);
    let r = call(
        &h,
        &c,
        "steam.gamefiles.read",
        json!({"appid": 620, "root": "install", "path": "portal2/cfg/config.cfg", "maxBytes": 3, "offset": 2}),
    )
    .await
    .unwrap();
    assert_eq!(r["data"], "cde");
    assert_eq!(r["size"], 8);
    let r = call(
        &h,
        &c,
        "steam.gamefiles.read",
        json!({"appid": 620, "root": "install", "path": "portal2/cfg/config.cfg", "maxBytes": 2, "fromEnd": true}),
    )
    .await
    .unwrap();
    assert_eq!(r["data"], "gh");
    assert_eq!(
        call(&h, &c, "steam.gamefiles.fileVersion", json!({"appid": 620, "root": "install", "path": "bin.dll"}))
            .await
            .unwrap(),
        Value::Null,
        "not a PE file"
    );
    for path in ["link.cfg", "etc/hostname"] {
        let e =
            code(call(&h, &c, "steam.gamefiles.read", json!({"appid": 620, "root": "install", "path": path})).await);
        assert_eq!(e, ErrorCode::Eperm, "{path} goes through a link");
    }
    assert_eq!(
        code(
            call(
                &h,
                &c,
                "steam.gamefiles.read",
                json!({"appid": 620, "root": "install", "path": "../Portal 2/bin.dll"})
            )
            .await
        ),
        ErrorCode::Einval
    );
    assert_eq!(
        code(call(&h, &c, "steam.gamefiles.stat", json!({"appid": 620, "root": "install", "path": "nope"})).await),
        ErrorCode::Enoent
    );
    // The prefix: absent, then present with its private parts refused.
    assert_eq!(
        code(call(&h, &c, "steam.gamefiles.stat", json!({"appid": 620, "root": "prefix", "path": "drive_c"})).await),
        ErrorCode::Enoent
    );
    let pfx = steam_root(&h).join("steamapps/compatdata/620/pfx");
    fs::create_dir_all(pfx.join("drive_c/users/steamuser")).unwrap();
    fs::write(pfx.join("drive_c/users/steamuser/save.dat"), "s").unwrap();
    fs::write(pfx.join("drive_c/game.log"), "log").unwrap();
    fs::write(pfx.join("user.reg"), "reg").unwrap();
    let r = call(&h, &c, "steam.gamefiles.read", json!({"appid": 620, "root": "prefix", "path": "drive_c/game.log"}))
        .await
        .unwrap();
    assert_eq!(r["data"], "log");
    for path in ["drive_c/users/steamuser/save.dat", "user.reg"] {
        assert_eq!(
            code(call(&h, &c, "steam.gamefiles.read", json!({"appid": 620, "root": "prefix", "path": path})).await),
            ErrorCode::Eperm,
            "{path}"
        );
    }
    // steam.gamefiles.find allows one call per second per plugin: a second plugin finds.
    let c2 = call_ctx(
        &harness::manifest("io.example.steam.l0b", json!({"permissions": ["steam.gamefiles.read"]})).to_string(),
        &[Permission::SteamGamefilesRead],
    );
    let found =
        call(&h, &c2, "steam.gamefiles.find", json!({"appid": 620, "root": "prefix", "names": ["*"]})).await.unwrap();
    let paths: Vec<&str> = found["files"].as_array().unwrap().iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["drive_c/game.log"], "users/ and the registry are not found");
    // Unknown and non-installed apps.
    assert_eq!(
        code(call(&h, &c, "steam.gamefiles.stat", json!({"appid": 9, "root": "install", "path": "x"})).await),
        ErrorCode::Enoent
    );
    h.shutdown().await;
}

#[tokio::test]
async fn home_and_system_reads_take_only_listed_paths() {
    let h = HarnessBuilder::new().fake_steam().start().await;
    let home = h.steam.as_ref().unwrap().home.clone();
    fs::create_dir_all(home.join(".config/MangoHud")).unwrap();
    fs::write(home.join(".config/MangoHud/MangoHud.conf"), "fps_limit=40\n").unwrap();
    fs::write(home.join(".config/MangoHud/other.conf"), "no").unwrap();
    fs::create_dir_all(home.join(".local/share/xess")).unwrap();
    symlink(home.join(".config/MangoHud/MangoHud.conf"), home.join(".local/share/xess/status")).unwrap();
    let m = manifest(json!({
        "permissions": ["fs.home.read", "fs.system.read"],
        "homeRead": [".config/MangoHud/MangoHud.conf", ".local/share/xess/status", ".cache/none/x"],
        "systemRead": ["/etc/os-release", "/etc/private.conf"],
    }));
    let c = call_ctx(&m, &[Permission::FsHomeRead, Permission::FsSystemRead]);

    let t = call(&h, &c, "fs.home.read", json!({"path": ".config/MangoHud/MangoHud.conf"})).await.unwrap();
    assert_eq!(t, "fps_limit=40\n");
    let t =
        call(&h, &c, "fs.home.read", json!({"path": ".config/MangoHud/MangoHud.conf", "maxBytes": 3})).await.unwrap();
    assert_eq!(t, "fps");
    let st = call(&h, &c, "fs.home.stat", json!({"path": ".config/MangoHud/MangoHud.conf"})).await.unwrap();
    assert_eq!(st["size"], 13);
    assert_eq!(
        code(call(&h, &c, "fs.home.read", json!({"path": ".config/MangoHud/other.conf"})).await),
        ErrorCode::Eperm
    );
    assert_eq!(
        code(call(&h, &c, "fs.home.read", json!({"path": ".local/share/xess/status"})).await),
        ErrorCode::Eperm,
        "a link"
    );
    assert_eq!(code(call(&h, &c, "fs.home.stat", json!({"path": ".cache/none/x"})).await), ErrorCode::Enoent);

    let sys = h.root().join("system");
    fs::create_dir_all(sys.join("etc")).unwrap();
    fs::write(sys.join("etc/os-release"), "ID=steamos\n").unwrap();
    fs::set_permissions(sys.join("etc/os-release"), fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(sys.join("etc/private.conf"), "secret").unwrap();
    fs::set_permissions(sys.join("etc/private.conf"), fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(call(&h, &c, "fs.system.read", json!({"path": "/etc/os-release"})).await.unwrap(), "ID=steamos\n");
    assert_eq!(call(&h, &c, "fs.system.stat", json!({"path": "/etc/os-release"})).await.unwrap()["size"], 11);
    assert_eq!(
        code(call(&h, &c, "fs.system.read", json!({"path": "/etc/private.conf"})).await),
        ErrorCode::Eperm,
        "not world-readable"
    );
    assert_eq!(
        code(call(&h, &c, "fs.system.read", json!({"path": "/etc/hostname"})).await),
        ErrorCode::Eperm,
        "not listed"
    );
    h.shutdown().await;
}

const LO: &str = r#""launchOptions":{"vars":[{"name":"XESS","values":"^(0|1)$"}],"args":[{"value":"-dx12"}]}"#;

fn lo_manifest() -> String {
    let base =
        harness::manifest(ID, json!({"permissions": ["steam.apps.launchOptions", "steam.apps.read"]})).to_string();
    format!("{},{LO}}}", &base[..base.len() - 1])
}

fn write_launch_options(h: &Harness, appid: u32, text: &str) {
    let cfg = steam_root(h).join("userdata/39734273/config/localconfig.vdf");
    fs::write(
        cfg,
        format!(
            "\"UserLocalConfigStore\" {{ \"Software\" {{ \"Valve\" {{ \"Steam\" {{ \"apps\" {{ \"{appid}\" {{ \"LaunchOptions\" \"{text}\" }} }} }} }} }} }}"
        ),
    )
    .unwrap();
}

#[tokio::test]
async fn launch_options_without_the_shim_read_the_file_and_refuse_writes() {
    let h = HarnessBuilder::new().fake_steam().start().await;
    write_launch_options(&h, 620, "XESS=0 %command% -novid");
    let m = lo_manifest();
    let c = call_ctx(&m, &[Permission::SteamAppsLaunchOptions, Permission::SteamAppsRead]);
    let info = call(&h, &c, "steam.apps.launchOptions.get", json!({"appid": 620})).await.unwrap();
    assert_eq!(info["text"], "XESS=0 %command% -novid");
    assert_eq!(info["managed"]["vars"], json!({"XESS": "0"}));
    assert_eq!(info["managed"]["args"], json!([]));
    let e =
        call(&h, &c, "steam.apps.launchOptions.set", json!({"appid": 620, "vars": {"XESS": "1"}})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Enotsup, "writes need the shim: {e:?}");
    assert_eq!(code(call(&h, &c, "steam.apps.launchOptions.get", json!({"appid": 9})).await), ErrorCode::Enoent);
    // steam.call without L2 is refused too.
    let m = manifest(json!({"permissions": ["steam.shim"]}));
    let sc = call_ctx(&m, &[Permission::SteamShim]);
    let r = call(&h, &sc, "steam.call", json!({"method": "Apps.GetPlaytime", "args": []})).await;
    assert!(matches!(code(r), ErrorCode::Eperm | ErrorCode::Enotsup));
    h.shutdown().await;
}

#[tokio::test]
async fn the_name_of_a_game_never_installed_here_is_steams() {
    let link = FakeShimLink::connected();
    link.respond(|r| match r {
        ShimRequest::Internal { op: InternalOp::AppName, appid: AppId(570), .. } => Ok(json!({"name": "Dota\u{7} 2"})),
        _ => Err(RpcError::new(ErrorCode::Etimedout, "no answer")),
    });
    let link2 = link.clone();
    let h = HarnessBuilder::new().fake_steam().configure(move |c| c.steam.link_override = Some(link2)).start().await;
    h.ctx().set_setting("layers.l2", &json!(true)).unwrap();
    let ctx = h.ctx().clone();
    wait_for("L2 ok", || ctx.layer_health().l2.state == LayerState::Ok).await;
    let steam = &h.ctx().svc().steam;
    let dota = steam.app_ctx(AppId(570)).await.unwrap();
    assert_eq!((dota.name.as_str(), dota.installed), ("Dota 2", false));
    assert_eq!(steam.app_ctx(AppId(440)).await.unwrap().name, "", "Steam does not answer");
    let asked = link.requests().len();
    assert_eq!(steam.app_ctx(AppId(620)).await.unwrap().name, "Portal 2");
    assert_eq!(link.requests().len(), asked, "a name from Steam's files needs no request");
    h.shutdown().await;
}

/// `steam.apps.library`: Steam's own pages, checked, without shortcuts or Home; refused without the shim.
#[tokio::test]
async fn the_library_is_steams_pages_checked() {
    let link = FakeShimLink::connected();
    let game = |appid: u32| json!({"appid": appid, "name": "G", "installed": false, "tags": [19], "deck": 3, "vrOnly": false, "shared": false, "hidden": false});
    link.respond(move |r| match r {
        ShimRequest::Internal { op: InternalOp::LibraryRead, appid: AppId(1), .. } => {
            Ok(json!({"games": (0..500).map(|i| game(570 + i)).collect::<Vec<_>>(), "tagNames": {"19": "Action"}, "next": 1069}))
        }
        ShimRequest::Internal { op: InternalOp::LibraryRead, appid: AppId(7), .. } => {
            Ok(json!({"games": [], "tagNames": {}, "next": 7}))
        }
        ShimRequest::Internal { op: InternalOp::LibraryRead, appid: AppId(1070), .. } => {
            Ok(json!({"games": [game(2000), game(2_147_483_649)], "tagNames": {}}))
        }
        ShimRequest::Internal { op: InternalOp::LibraryRead, appid: AppId(9), .. } => {
            Ok(json!({"games": [{"appid": 620, "name": "G", "installed": false, "tags": [], "deck": 7, "vrOnly": false, "shared": false, "hidden": false}], "tagNames": {}}))
        }
        _ => Err(RpcError::new(ErrorCode::Etimedout, "no answer")),
    });
    let m = manifest(json!({"permissions": ["steam.apps.read"]}));
    let c = call_ctx(&m, &[Permission::SteamAppsRead]);
    let off = HarnessBuilder::new().fake_steam().start().await;
    off.ctx().state().update(|d| Ok(d.file.consent_words.insert(c.plugin.id.clone(), 1))).unwrap();
    assert_eq!(
        code(call(&off, &c, "steam.apps.library", json!({})).await),
        ErrorCode::Enotsup,
        "only Steam has the library"
    );
    off.shutdown().await;
    let link2 = link.clone();
    let h = HarnessBuilder::new().fake_steam().configure(move |c| c.steam.link_override = Some(link2)).start().await;
    h.ctx().set_setting("layers.l2", &json!(true)).unwrap();
    let ctx = h.ctx().clone();
    wait_for("L2 ok", || ctx.layer_health().l2.state == LayerState::Ok).await;
    let e = call(&h, &c, "steam.apps.library", json!({})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm, "consent of earlier words did not name it: {e:?}");
    ctx.state().update(|d| Ok(d.file.consented_api.insert(c.plugin.id.clone(), "1.2.0".into()))).unwrap();
    assert_eq!(
        code(call(&h, &c, "steam.apps.library", json!({})).await),
        ErrorCode::Eperm,
        "a 1.2.0 host that showed the old words"
    );
    ctx.state().update(|d| Ok(d.file.consent_words.insert(c.plugin.id.clone(), 1))).unwrap();
    let page = call(&h, &c, "steam.apps.library", json!({})).await.unwrap();
    assert_eq!((page["games"][0]["appid"].clone(), page["tagNames"].clone()), (json!(570), json!({"19": "Action"})));
    assert_eq!(page["next"], 1069);
    let last = call(&h, &c, "steam.apps.library", json!({"after": page["next"]})).await.unwrap();
    assert_eq!(last["games"].as_array().unwrap().len(), 1, "no shortcut: {last}");
    assert_eq!((last["games"][0]["appid"].clone(), last.get("next")), (json!(2000), None));
    let e = call(&h, &c, "steam.apps.library", json!({"after": 6})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Einternal, "a next page after one that is not full would go round: {e:?}");
    assert_eq!(
        call(&h, &c, "steam.apps.library", json!({"after": 4_294_967_295u32})).await.unwrap(),
        json!({"games": [], "tagNames": {}})
    );
    let e = call(&h, &c, "steam.apps.library", json!({"after": 8})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Einternal, "a Deck rating out of range is refused: {e:?}");
    let none = call_ctx(&m, &[]);
    assert_eq!(code(call(&h, &none, "steam.apps.library", json!({})).await), ErrorCode::Eperm);
    assert_eq!(code(call(&h, &c, "steam.apps.library", json!({"after": 0})).await), ErrorCode::Einval);
    h.shutdown().await;
}

/// Artwork of a game never installed here: for a plugin that may see the library, when Steam knows the game. Undoing
/// needs only the plugin's own record, and Steam is told when there was something to undo.
#[tokio::test]
async fn artwork_is_for_every_game_steam_knows() {
    let link = FakeShimLink::connected();
    link.respond(|r| match r {
        ShimRequest::Internal { op: InternalOp::AppName, appid, .. } => {
            Ok(json!({"name": if appid.0 == 570 { "Dota 2" } else { "" }}))
        }
        ShimRequest::Internal { op: InternalOp::AppArtworkChanged, .. } => Ok(json!({})),
        _ => Err(RpcError::new(ErrorCode::Etimedout, "no answer")),
    });
    let link2 = link.clone();
    let h = HarnessBuilder::new().fake_steam().configure(move |c| c.steam.link_override = Some(link2)).start().await;
    h.ctx().set_setting("layers.l2", &json!(true)).unwrap();
    let ctx = h.ctx().clone();
    wait_for("L2 ok", || ctx.layer_health().l2.state == LayerState::Ok).await;
    let m = manifest(json!({"permissions": ["steam.artwork", "steam.apps.read"]}));
    let blind = call_ctx(&m, &[Permission::SteamArtwork]);
    let c = call_ctx(&m, &[Permission::SteamArtwork, Permission::SteamAppsRead]);
    // No such image: a game the plugin may set gets past the check of the game.
    let set = |appid: u32| json!({"appid": appid, "kind": "grid", "path": "asset:assets/none.png"});
    let unknown = |e: RpcError| e.message.contains("is not known on this device");
    assert!(!unknown(call(&h, &c, "steam.artwork.set", set(570)).await.unwrap_err()));
    assert!(unknown(call(&h, &blind, "steam.artwork.set", set(570)).await.unwrap_err()), "needs steam.apps.read");
    assert!(unknown(call(&h, &c, "steam.artwork.set", set(999_999)).await.unwrap_err()), "Steam does not know it");
    // Its details: only the name Steam knows.
    let d = call(&h, &c, "steam.apps.details", json!({"appid": 570})).await.unwrap();
    assert_eq!(d, json!({"appid": 570, "name": "Dota 2", "installed": false, "isShortcut": false}));
    assert_eq!(code(call(&h, &c, "steam.apps.details", json!({"appid": 999_999})).await), ErrorCode::Enoent);

    let grid = steam_root(&h).join("userdata/39734273/config/grid");
    fs::create_dir_all(&grid).unwrap();
    fs::write(grid.join("570.json"), r#"{"nVersion":1}"#).unwrap();
    let told = || -> Vec<Option<String>> {
        let text = |r: &ShimRequest| match r {
            ShimRequest::Internal { op: InternalOp::AppArtworkChanged, text, .. } => Some(text.clone()),
            _ => None,
        };
        link.requests().iter().filter_map(text).collect()
    };
    let reset = json!({"appid": 570, "kind": "grid"});
    assert_eq!(call(&h, &blind, "steam.artwork.reset", reset.clone()).await.unwrap(), json!({}));
    assert!(told().is_empty(), "nothing to undo");
    let dir = h.ctx().paths().plugin_data_dir(&c.plugin.id).join("artwork-backup");
    fs::create_dir_all(&dir).unwrap();
    let entry = json!({"account": 39734273, "appid": 570, "kind": "grid", "written": "00", "backups": []});
    fs::write(dir.join("ledger.json"), json!({"version": 1, "entries": [entry]}).to_string()).unwrap();
    assert_eq!(call(&h, &blind, "steam.artwork.reset", reset).await.unwrap(), json!({}));
    assert_eq!(told(), [Some(r#"{"nVersion":1}"#.to_owned())], "the logo position goes back as it is");
    h.shutdown().await;
}

#[tokio::test]
async fn launch_options_through_the_shim_and_running_apps() {
    let link = FakeShimLink::connected();
    link.launch_options.lock().unwrap().insert(620, "gamemoderun %command%".into());
    let link2 = link.clone();
    let h = HarnessBuilder::new()
        .fake_steam()
        .configure(move |c| {
            c.steam.link_override = Some(link2);
            c.steam.timing.apps_poll = Duration::from_millis(100);
        })
        .start()
        .await;
    h.ctx().set_setting("layers.l2", &json!(true)).unwrap();
    let ctx = h.ctx().clone();
    wait_for("L2 ok", || ctx.layer_health().l2.state == LayerState::Ok).await;

    let m = lo_manifest();
    let c = call_ctx(&m, &[Permission::SteamAppsLaunchOptions, Permission::SteamAppsRead]);
    let info = call(&h, &c, "steam.apps.launchOptions.get", json!({"appid": 620})).await.unwrap();
    assert_eq!(info["text"], "gamemoderun %command%");
    let r = call(
        &h,
        &c,
        "steam.apps.launchOptions.set",
        json!({"appid": 620, "vars": {"XESS": "1"}, "args": {"add": ["-dx12"]}}),
    )
    .await
    .unwrap();
    assert_eq!(r["text"], "XESS=1 gamemoderun %command% -dx12");
    assert_eq!(link.launch_options.lock().unwrap()[&620], "XESS=1 gamemoderun %command% -dx12");
    let e =
        call(&h, &c, "steam.apps.launchOptions.set", json!({"appid": 620, "vars": {"MESA": "1"}})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Eperm, "undeclared variable");

    // A game starts (fake /proc): events, running set, focus, current app; writes are refused.
    let mut sub = h.ctx().subscribe("test");
    let proc = h.root().join("proc");
    fake_process(&proc, 4242, "steam", None, 100);
    fake_process(&proc, 5000, "portal2_linux", Some(&["SteamAppId=620", "HOME=/x"]), 200);
    let started = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Received::Event(Event::Plugin(HostEvent::AppStarted { appid }))) = sub.recv().await {
                return appid;
            }
        }
    })
    .await
    .expect("app.started");
    assert_eq!(started, AppId(620));
    let svc = h.ctx().svc().steam.clone();
    assert_eq!(svc.running_apps(), vec![AppId(620)]);
    assert_eq!(svc.focus_ctx().appid, Some(AppId(620)));
    let cur = call(&h, &c, "steam.apps.current", json!({})).await.unwrap();
    assert_eq!(cur, json!({"appid": 620, "name": "Portal 2"}));
    let e =
        call(&h, &c, "steam.apps.launchOptions.set", json!({"appid": 620, "vars": {"XESS": "0"}})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Ebusy);
    // It stops.
    fs::remove_dir_all(proc.join("5000")).unwrap();
    let stopped = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(Received::Event(Event::Plugin(HostEvent::AppStopped { appid }))) = sub.recv().await {
                return appid;
            }
        }
    })
    .await
    .expect("app.stopped");
    assert_eq!(stopped, AppId(620));
    assert!(svc.running_apps().is_empty());
    assert_eq!(svc.focus_ctx().appid, None);
    h.shutdown().await;
}

#[tokio::test]
async fn session_env_and_units_from_the_user_manager() {
    let session = Arc::new(FakeUserSession::with(
        &[
            "XDG_CURRENT_DESKTOP=gamescope",
            "VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.x86_64.json",
            "SECRET_THING=x",
        ],
        &[UnitState {
            unit: "xess-check.service".into(),
            load: "loaded".into(),
            active: "active".into(),
            file: "enabled".into(),
        }],
    ));
    let s2 = session.clone();
    let h = HarnessBuilder::new().fake_steam().configure(move |c| c.steam.session = s2).start().await;
    let m = manifest(json!({
        "permissions": ["session.env.read", "systemd.user.read"],
        "envRead": ["XDG_CURRENT_DESKTOP", "VK_DRIVER_FILES", "MESA_LOADER_DRIVER_OVERRIDE"],
        "userUnits": ["xess-check.service", "absent.timer"],
    }));
    let c = call_ctx(&m, &[Permission::SessionEnvRead, Permission::SystemdUserRead]);
    let env = call(&h, &c, "session.env.read", json!({"source": "session"})).await.unwrap();
    assert_eq!(
        env,
        json!({"XDG_CURRENT_DESKTOP": "gamescope", "VK_DRIVER_FILES": "/usr/share/vulkan/icd.d/radeon_icd.x86_64.json"}),
        "only the declared names"
    );
    assert_eq!(
        code(call(&h, &c, "session.env.read", json!({"source": "steam"})).await),
        ErrorCode::Enoent,
        "Steam is not running"
    );
    let proc = h.root().join("proc");
    fake_process(&proc, 4242, "steam", Some(&["XDG_CURRENT_DESKTOP=KDE", "LD_PRELOAD=/x.so"]), 100);
    let env = call(&h, &c, "session.env.read", json!({"source": "steam"})).await.unwrap();
    assert_eq!(env, json!({"XDG_CURRENT_DESKTOP": "KDE"}));
    let units = call(&h, &c, "systemd.user.units", json!({})).await.unwrap();
    assert_eq!(
        units,
        json!([
            {"unit": "xess-check.service", "load": "loaded", "active": "active", "file": "enabled"},
            {"unit": "absent.timer", "load": "not-found", "active": "inactive", "file": ""},
        ])
    );
    assert!(session.restarted().is_empty());
    h.shutdown().await;
}

#[tokio::test]
async fn debug_flag_follows_layers_l2_and_is_recorded() {
    let h = HarnessBuilder::new()
        .fake_steam()
        .configure(|c| c.steam.timing.apps_poll = Duration::from_millis(50))
        .start()
        .await;
    let flag = steam_root(&h).join(".cef-enable-remote-debugging");
    let manifest_file = h.paths.install_manifest_file();
    assert!(!flag.exists());
    h.ctx().set_setting("layers.l2", &json!(true)).unwrap();
    wait_for("the flag", || flag.exists()).await;
    let recorded = fs::read_to_string(&manifest_file).unwrap();
    assert!(recorded.contains(".cef-enable-remote-debugging"), "{recorded}");
    let health = h.ctx().svc().steam.health().await;
    assert!(health.debug_flag.present);
    // No DevTools port in the fake config: L2 is unavailable, not ok.
    let ctx = h.ctx().clone();
    wait_for("L2 health", || ctx.layer_health().l2.state == LayerState::Unavailable).await;
    // deleted while hostd runs: made again for Steam's next start
    fs::remove_file(&flag).unwrap();
    wait_for("the flag made again", || flag.exists()).await;
    h.ctx().set_setting("layers.l2", &json!(false)).unwrap();
    wait_for("the flag removed", || !flag.exists()).await;
    wait_for("manifest entry removed", || {
        !fs::read_to_string(&manifest_file).unwrap_or_default().contains(".cef-enable-remote-debugging")
    })
    .await;
    assert_eq!(h.ctx().layer_health().l2.state, LayerState::Off);
    h.shutdown().await;
}

#[tokio::test]
async fn health_parts() {
    let h = HarnessBuilder::new().fake_steam().start().await;
    let r = h.ctx().svc().steam.health().await;
    assert!(!r.steam.running);
    assert_eq!(r.restart_tracker.lines, 0);
    assert!(r.l3.data_pack.is_none());
    assert!(r.l3.points.is_empty());
    let proc = h.root().join("proc");
    fs::write(proc.join("uptime"), "1000.00 1.00\n").unwrap();
    fake_process(&proc, 4242, "steam", None, 90_000);
    fs::create_dir_all(h.root().join("tmp")).unwrap();
    fs::write(h.root().join("tmp/steamos-short-session-tracker"), "1\n2\n").unwrap();
    fs::create_dir_all(steam_root(&h).join("steamui")).unwrap();
    fs::write(steam_root(&h).join("steamui/changelist.txt"), "11272995\nmore\n").unwrap();
    let r = h.ctx().svc().steam.health().await;
    assert!(r.steam.running);
    assert_eq!(r.steam.uptime_s, Some(100));
    assert_eq!(r.restart_tracker.lines, 2);
    h.shutdown().await;
}

/// Attack on the prefix rules: spellings of `drive_c/users/` and the registry files that a
/// case-sensitive check, a `..`, an empty or `.` segment, a control character or Proton's own
/// `dosdevices` links would let through. Each is refused before or at the open; a real prefix's
/// `dosdevices/z:` link to `/` is never followed.
#[tokio::test]
async fn prefix_spellings_never_reach_users_or_the_registry() {
    let h = HarnessBuilder::new().fake_steam().start().await;
    let c = call_ctx(&manifest(json!({"permissions": ["steam.gamefiles.read"]})), &[Permission::SteamGamefilesRead]);
    let pfx = steam_root(&h).join("steamapps/compatdata/620/pfx");
    fs::create_dir_all(pfx.join("drive_c/users/steamuser")).unwrap();
    fs::create_dir_all(pfx.join("dosdevices")).unwrap();
    fs::write(pfx.join("drive_c/users/steamuser/save.dat"), "s").unwrap();
    fs::write(pfx.join("system.reg"), "r").unwrap();
    symlink("/", pfx.join("dosdevices/z:")).unwrap();
    symlink("../drive_c", pfx.join("dosdevices/c:")).unwrap();
    for (path, want) in [
        ("DRIVE_C/USERS/steamuser/save.dat", ErrorCode::Eperm),
        ("drive_c/Users/steamuser/save.dat", ErrorCode::Eperm),
        ("drive_c/users", ErrorCode::Eperm),
        ("drive_c/USERS", ErrorCode::Eperm),
        ("SYSTEM.REG", ErrorCode::Eperm),
        ("User.Reg", ErrorCode::Eperm),
        ("userdef.REG", ErrorCode::Eperm),
        ("drive_c/../system.reg", ErrorCode::Einval),
        ("drive_c/./users/steamuser/save.dat", ErrorCode::Einval),
        ("drive_c//users/steamuser/save.dat", ErrorCode::Einval),
        ("./system.reg", ErrorCode::Einval),
        ("/drive_c/users/steamuser/save.dat", ErrorCode::Einval),
        ("drive_c/users\u{200b}/steamuser/save.dat", ErrorCode::Einval),
        ("drive_c/users\u{0}/x", ErrorCode::Einval),
        ("dosdevices/z:/etc/hostname", ErrorCode::Eperm),
        ("dosdevices/c:/users/steamuser/save.dat", ErrorCode::Eperm),
    ] {
        for method in ["steam.gamefiles.read", "steam.gamefiles.stat", "steam.gamefiles.fileVersion"] {
            let got = code(call(&h, &c, method, json!({"appid": 620, "root": "prefix", "path": path})).await);
            assert_eq!(got, want, "{method} {path:?}");
        }
    }
    // find never lists them, whatever the glob, and never follows dosdevices.
    let found = call(
        &h,
        &c,
        "steam.gamefiles.find",
        json!({"appid": 620, "root": "prefix", "names": ["*.dat", "*.REG", "*hostname*", "*"]}),
    )
    .await
    .unwrap();
    assert_eq!(found["files"], json!([]), "{found}");
    h.shutdown().await;
}
