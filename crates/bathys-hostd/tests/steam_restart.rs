// SPDX-License-Identifier: GPL-2.0-or-later
//! The §4 Steam restart rule through the `steam.restart` op: only a trusted host window may ask;
//! Steam must be running and have run for 90 s (fake `/proc` uptime); SteamOS's short-session
//! tracker must be empty (a fake tracker file); `steam-launcher.service` must be loaded in the
//! user manager (a fake one), else `ENOTSUP` with the mode-switch advice; a running game needs a
//! confirmed host dialog naming it on the requesting connection.

mod harness;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use bathys_hostd::steam::session::{FakeUserSession, STEAM_LAUNCHER_UNIT};
use bathys_hostd::types::{ClientKind, ErrorCode};
use bathys_proto::rpc::broker::UnitState;
use harness::{assert_code, Client, Harness, HarnessBuilder};
use serde_json::json;

/// `<proc>/<pid>` with `stat` (start time in ticks of 1/100 s), `cmdline` and an optional
/// `environ`.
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

fn launcher(load: &str) -> UnitState {
    UnitState { unit: STEAM_LAUNCHER_UNIT.into(), load: load.into(), active: "active".into(), file: "static".into() }
}

async fn start(session: Arc<FakeUserSession>) -> Harness {
    HarnessBuilder::new()
        .fake_steam()
        .configure(move |c| {
            c.steam.session = session;
            c.steam.timing.apps_poll = Duration::from_millis(100);
        })
        .start()
        .await
}

/// `steam.restart` sent without waiting, so the dialog it opens can be answered first.
async fn send_restart(c: &mut Client, id: u64) {
    c.send_text(&json!({"id": id, "op": "steam.restart", "p": {}}).to_string()).await;
}

#[tokio::test]
async fn restart_conditions_in_order() {
    let session = Arc::new(FakeUserSession::with(&[], &[]));
    let h = start(session.clone()).await;
    let proc = h.root().join("proc");
    let tracker = h.root().join("tmp/steamos-short-session-tracker");

    let mut web = h.connect(ClientKind::Web).await;
    assert_code(web.request("steam.restart", json!({})).await, ErrorCode::Eperm);

    let mut home = h.connect(ClientKind::Home).await;
    let e = assert_code(home.request("steam.restart", json!({})).await, ErrorCode::Ebusy);
    assert!(e.message.contains("not running"), "{}", e.message);

    // Steam started 30 s ago (boot + 970 s; uptime 1000 s).
    fs::write(proc.join("uptime"), "1000.00 10.00\n").unwrap();
    fake_process(&proc, 4242, "steam", None, 97_000);
    let e = assert_code(home.request("steam.restart", json!({})).await, ErrorCode::Ebusy);
    assert!(e.message.contains("90 s"), "{}", e.message);

    // 100 s; the tracker lists a short session.
    fs::write(proc.join("4242/stat"), "4242 (steam) S 1 4242 4242 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 90000 0 0\n")
        .unwrap();
    fs::create_dir_all(tracker.parent().unwrap()).unwrap();
    fs::write(&tracker, "1700000000\n").unwrap();
    let e = assert_code(home.request("steam.restart", json!({})).await, ErrorCode::Ebusy);
    assert!(e.message.contains("short-session"), "{}", e.message);

    // Empty tracker; no steam-launcher.service: ENOTSUP with the Desktop Mode advice.
    fs::write(&tracker, "").unwrap();
    let e = assert_code(home.request("steam.restart", json!({})).await, ErrorCode::Enotsup);
    assert!(e.message.contains("Desktop Mode"), "{}", e.message);
    assert!(session.restarted().is_empty());

    // The unit exists but Steam runs outside it (Desktop Mode, the VM device test): the same, nothing restarted.
    let inactive = UnitState { active: "inactive".into(), ..launcher("loaded") };
    session.units.lock().unwrap().insert(STEAM_LAUNCHER_UNIT.into(), inactive);
    let e = assert_code(home.request("steam.restart", json!({})).await, ErrorCode::Enotsup);
    assert!(e.message.contains("close Steam and open it again"), "{}", e.message);
    assert!(session.restarted().is_empty());

    // The unit runs Steam: restarted.
    session.units.lock().unwrap().insert(STEAM_LAUNCHER_UNIT.into(), launcher("loaded"));
    home.request("steam.restart", json!({})).await.expect("restart");
    assert_eq!(session.restarted(), [STEAM_LAUNCHER_UNIT]);
    h.shutdown().await;
}

#[tokio::test]
async fn a_running_game_needs_a_confirmed_dialog() {
    let session = Arc::new(FakeUserSession::with(&[], &[launcher("loaded")]));
    let h = start(session.clone()).await;
    let proc = h.root().join("proc");
    fs::write(proc.join("uptime"), "1000.00 10.00\n").unwrap();
    fake_process(&proc, 4242, "steam", None, 10_000);
    fake_process(&proc, 5000, "portal2_linux", Some(&["SteamAppId=620"]), 20_000);
    let mut home = h.connect(ClientKind::Home).await;

    // Cancelled: EBUSY, nothing restarted.
    send_restart(&mut home, 900).await;
    let d = home.push_named("dialog.open", Duration::from_secs(5)).await.expect("a host dialog");
    assert_eq!(d.p["title"], "Restart Steam?");
    // Drawn under the reserved host id (§3.2), which no plugin manifest may use.
    assert_eq!(d.p["plugin"], bathys_proto::api::HOST_PLUGIN_ID);
    assert_eq!(d.p["pluginName"], bathys_proto::api::HOST_PLUGIN_NAME);
    assert!(bathys_proto::api::is_host_plugin_id(d.p["plugin"].as_str().unwrap()));
    assert!(d.p["body"].as_str().unwrap().contains("Portal 2"), "{}", d.p);
    assert_eq!(d.p["destructive"], true);
    let dialog_id = d.p["dialogId"].as_str().unwrap().to_owned();
    home.send_text(
        &json!({"id": 901, "op": "dialog.answer", "p": {"dialogId": dialog_id, "value": false}}).to_string(),
    )
    .await;
    let e = assert_code(home.response(900).await, ErrorCode::Ebusy);
    assert!(e.message.contains("not confirmed"), "{}", e.message);
    assert!(session.restarted().is_empty());

    // Confirmed: restarted. The cancelled sheet opens again: hostd's own dialogs are never dismissed (§5.3).
    send_restart(&mut home, 902).await;
    let d = home.push_named("dialog.open", Duration::from_secs(5)).await.expect("a cancelled host sheet opens again");
    let dialog_id = d.p["dialogId"].as_str().unwrap().to_owned();
    home.send_text(&json!({"id": 903, "op": "dialog.answer", "p": {"dialogId": dialog_id, "value": true}}).to_string())
        .await;
    home.response(902).await.expect("restart after confirming");
    assert_eq!(session.restarted(), [STEAM_LAUNCHER_UNIT]);
    h.shutdown().await;
}

/// Answer the restart dialog pushed to `home` with `value` (request `id`).
async fn answer_dialog(home: &mut Client, id: u64, value: bool) {
    let d = home.push_named("dialog.open", Duration::from_secs(5)).await.expect("a host dialog");
    let dialog_id = d.p["dialogId"].as_str().unwrap().to_owned();
    home.send_text(&json!({"id": id, "op": "dialog.answer", "p": {"dialogId": dialog_id, "value": value}}).to_string())
        .await;
}

/// Attack on the restart rule: the conditions are checked when the user is asked, the dialog
/// stays open, and meanwhile Steam restarts on its own, a short session is recorded or another
/// game starts. A confirm given afterwards must not restart Steam.
#[tokio::test]
async fn conditions_are_checked_again_after_the_dialog() {
    let session = Arc::new(FakeUserSession::with(&[], &[launcher("loaded")]));
    let h = start(session.clone()).await;
    let proc = h.root().join("proc");
    let tracker = h.root().join("tmp/steamos-short-session-tracker");
    fs::create_dir_all(tracker.parent().unwrap()).unwrap();
    fs::write(proc.join("uptime"), "1000.00 10.00\n").unwrap();
    fake_process(&proc, 4242, "steam", None, 10_000);
    fake_process(&proc, 5000, "portal2_linux", Some(&["SteamAppId=620"]), 20_000);
    let mut home = h.connect(ClientKind::Home).await;

    // 1. Steam restarts by itself while the dialog is open (new pid, 5 s old).
    send_restart(&mut home, 910).await;
    let d = home.push_named("dialog.open", Duration::from_secs(5)).await.expect("a host dialog");
    fs::remove_dir_all(proc.join("4242")).unwrap();
    fake_process(&proc, 4300, "steam", None, 99_500);
    let dialog_id = d.p["dialogId"].as_str().unwrap().to_owned();
    home.send_text(&json!({"id": 911, "op": "dialog.answer", "p": {"dialogId": dialog_id, "value": true}}).to_string())
        .await;
    let e = assert_code(home.response(910).await, ErrorCode::Ebusy);
    assert!(e.message.contains("90 s"), "{}", e.message);
    assert!(session.restarted().is_empty(), "no restart within 90 s of Steam's own start");

    // 2. Same pid but a short session is recorded while the dialog is open.
    fs::remove_dir_all(proc.join("4300")).unwrap();
    fake_process(&proc, 4242, "steam", None, 10_000);
    send_restart(&mut home, 912).await;
    let d = home.push_named("dialog.open", Duration::from_secs(5)).await.expect("a host dialog");
    fs::write(&tracker, "1700000000\n").unwrap();
    let dialog_id = d.p["dialogId"].as_str().unwrap().to_owned();
    home.send_text(&json!({"id": 913, "op": "dialog.answer", "p": {"dialogId": dialog_id, "value": true}}).to_string())
        .await;
    let e = assert_code(home.response(912).await, ErrorCode::Ebusy);
    assert!(e.message.contains("short-session"), "{}", e.message);
    assert!(session.restarted().is_empty());
    fs::write(&tracker, "").unwrap();

    // 3. Steam was replaced by another process that is old enough: a different pid.
    send_restart(&mut home, 914).await;
    let d = home.push_named("dialog.open", Duration::from_secs(5)).await.expect("a host dialog");
    fs::remove_dir_all(proc.join("4242")).unwrap();
    fake_process(&proc, 4400, "steam", None, 10_000);
    let dialog_id = d.p["dialogId"].as_str().unwrap().to_owned();
    home.send_text(&json!({"id": 915, "op": "dialog.answer", "p": {"dialogId": dialog_id, "value": true}}).to_string())
        .await;
    let e = assert_code(home.response(914).await, ErrorCode::Ebusy);
    assert!(e.message.contains("restarted while the dialog"), "{}", e.message);
    assert!(session.restarted().is_empty());

    // 4. A second game starts while the dialog names only the first.
    send_restart(&mut home, 916).await;
    let d = home.push_named("dialog.open", Duration::from_secs(5)).await.expect("a host dialog");
    assert!(!d.p["body"].as_str().unwrap().contains("Half-Life"), "{}", d.p);
    fake_process(&proc, 5100, "hl2_linux", Some(&["SteamAppId=70"]), 30_000);
    let dialog_id = d.p["dialogId"].as_str().unwrap().to_owned();
    home.send_text(&json!({"id": 917, "op": "dialog.answer", "p": {"dialogId": dialog_id, "value": true}}).to_string())
        .await;
    let e = assert_code(home.response(916).await, ErrorCode::Ebusy);
    assert!(e.message.contains("started while the dialog"), "{}", e.message);
    assert!(session.restarted().is_empty());

    // Unchanged conditions: the confirm restarts.
    send_restart(&mut home, 918).await;
    answer_dialog(&mut home, 919, true).await;
    home.response(918).await.expect("restart after confirming");
    assert_eq!(session.restarted(), [STEAM_LAUNCHER_UNIT]);
    h.shutdown().await;
}

/// A web client or a client on the unix socket that did not say it is a host window cannot
/// restart Steam, cannot answer the host's restart dialog, and a dialog shown to Home cannot be
/// answered by another trusted connection.
#[tokio::test]
async fn only_the_asking_host_window_answers_the_restart_dialog() {
    let session = Arc::new(FakeUserSession::with(&[], &[launcher("loaded")]));
    let h = start(session.clone()).await;
    let proc = h.root().join("proc");
    fs::write(proc.join("uptime"), "1000.00 10.00\n").unwrap();
    fake_process(&proc, 4242, "steam", None, 10_000);
    fake_process(&proc, 5000, "portal2_linux", Some(&["SteamAppId=620"]), 20_000);
    let mut home = h.connect(ClientKind::Home).await;
    let mut cli = h.connect(ClientKind::Cli).await;
    let mut web = h.connect(ClientKind::Web).await;
    assert_code(web.request("steam.restart", json!({})).await, ErrorCode::Eperm);
    send_restart(&mut home, 930).await;
    let d = home.push_named("dialog.open", Duration::from_secs(5)).await.expect("a host dialog");
    let dialog_id = d.p["dialogId"].as_str().unwrap().to_owned();
    for c in [&mut cli, &mut web] {
        let e = assert_code(
            c.request("dialog.answer", json!({"dialogId": dialog_id, "value": true})).await,
            ErrorCode::Eperm,
        );
        assert!(!e.message.contains(&dialog_id), "{}", e.message);
    }
    assert!(session.restarted().is_empty());
    home.send_text(
        &json!({"id": 931, "op": "dialog.answer", "p": {"dialogId": dialog_id, "value": false}}).to_string(),
    )
    .await;
    assert_code(home.response(930).await, ErrorCode::Ebusy);
    assert!(session.restarted().is_empty());
    h.shutdown().await;
}
