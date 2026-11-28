// SPDX-License-Identifier: GPL-2.0-or-later
//! M5 over D-Bus (SPEC §11, §5.3): hostd's hardware service runs bathys-system's real clients
//! against a steamos-manager fake on a private session bus (local interfaces plus a relayed
//! `TdpLimit1`) and bathys-system's power-profiles-daemon, logind and Hw1 provider fakes on a
//! private system bus. Covers backend resolution and health as Home sees them, writes from a
//! plugin running in the native `bathys-runtime` through the real broker and supervisor (open
//! surface, leases, host-drawn confirms answered by Home, read-back, bounds), and the signals
//! hostd reacts to (`PropertiesChanged`, `NameOwnerChanged`, `PrepareForSleep`, the provider's
//! `Changed`). Needs `dbus-daemon` (skipped without it) and `cargo build -p bathys-runtime`.

mod hardware_support;
mod harness;

use std::path::Path;
use std::time::Duration;

use bathys_hostd::events::{Event, Received, Subscription};
use bathys_hostd::hardware::{HardwareBackends, HardwareTiming};
use bathys_hostd::types::{ClientKind, ErrorCode, PluginId};
use bathys_hostd::HostConfig;
use bathys_proto::api::{Backend, HardwareStateResult, Health, HostKnob, PpdPresence, Presence};
use bathys_proto::hardware::{ChangeReason, Knob};
use bathys_proto::rpc::HostEvent;
use bathys_system::gamescope::looks::FakeLooks;
use hardware_support::Buses;
use harness::{assert_code, manifest, Client, Harness, HarnessBuilder};
use serde_json::{json, Value};

const HW1_TDP: &str = "io.github.featherwolf.Bathysphere.Hw1.TdpLimit1";
const LOCAL_TDP: &str = "local.oxp3.Tdp";
const WAIT: Duration = Duration::from_secs(5);

fn fast() -> HardwareTiming {
    HardwareTiming {
        read_back: Duration::from_millis(400),
        read_back_poll: Duration::from_millis(20),
        power_poll: Duration::from_millis(50),
        ac_debounce: Duration::from_millis(100),
        resume_delay: Duration::from_millis(100),
        fake_poll: Duration::from_millis(50),
        refresh: Duration::from_secs(3600),
    }
}

async fn buses() -> Option<Buses> {
    Buses::start(bathys_hostd::config::current_uid()).await
}

/// A host on `b`'s buses with a battery at 64 % on mains (`prepare` may add fixture files
/// under the hardware root before it starts).
async fn start(b: &Buses, native: bool, prepare: impl FnOnce(&Path)) -> Harness {
    let mut builder = HarnessBuilder::new();
    if native {
        builder = builder.native_runtime();
    }
    let root = builder.root().join("sys-root");
    hardware_support::battery(&root, 64, true);
    prepare(&root);
    let (session, system) = (b.session.address.clone(), b.system.address.clone());
    builder
        .configure(move |cfg: &mut HostConfig| {
            cfg.hardware.backends = HardwareBackends::Buses { session, system, looks: Some(FakeLooks::new()) };
            cfg.hardware.timing = fast();
        })
        .start()
        .await
}

async fn state(c: &mut Client) -> HardwareStateResult {
    serde_json::from_value(c.request("hardware.state", json!({})).await.unwrap()).unwrap()
}

fn knob(s: &HardwareStateResult, k: Knob) -> HostKnob {
    s.knobs.iter().find(|x| x.knob == k).cloned().unwrap_or_else(|| panic!("no {k} in {s:#?}"))
}

/// The next `hardware.changed` push for `k` (others are skipped).
async fn pushed(c: &mut Client, k: Knob) -> bool {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        match c.push_named("hardware.changed", left).await {
            Some(p) if p.p["knob"] == json!(k.as_str()) => return true,
            Some(_) => {}
            None => return false,
        }
    }
}

/// The next host-bus event matching `f`.
async fn event(sub: &mut Subscription, mut f: impl FnMut(&Event) -> bool) -> Event {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        match tokio::time::timeout_at(deadline, sub.recv()).await {
            Ok(Some(Received::Event(e))) if f(&e) => return e,
            Ok(Some(_)) => {}
            Ok(None) => panic!("the host bus closed"),
            Err(_) => panic!("no matching event within {WAIT:?}"),
        }
    }
}

fn plugin_change(e: &Event, k: Knob, r: ChangeReason) -> bool {
    matches!(e, Event::Plugin(HostEvent::HardwareChanged { knob, reason }) if *knob == k && *reason == r)
}

/// A remotes.d registration of a non-cooperative `TdpLimit1` remote (another TDP daemon).
fn local_tdp_remote(root: &Path) {
    let d = root.join("usr/share/steamos-manager/remotes.d");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(
        d.join("oxp3-tdp.toml"),
        format!("[TdpLimit1]\nbus_name = \"{LOCAL_TDP}\"\nobject_path = \"/local/oxp3/Tdp\"\n"),
    )
    .unwrap();
}

#[tokio::test]
async fn backends_resolve_in_spec_order_over_d_bus() {
    let Some(b) = buses().await else { return };
    let h = start(&b, false, |_| {}).await;
    let mut home = h.connect(ClientKind::Home).await;

    let s = state(&mut home).await;
    // steamos-manager first (local, then relayed: here the provider's cooperative remote).
    let tdp = knob(&s, Knob::Tdp);
    assert_eq!(tdp.backend, format!("steamos-manager-remote:{HW1_TDP}"));
    assert_eq!(tdp.owner, "steam");
    assert!(tdp.co_writers.is_empty(), "the provider's own remote is cooperative: {tdp:?}");
    for k in [Knob::Gpu, Knob::ChargeLimit, Knob::Governor] {
        assert_eq!(knob(&s, k).backend, "steamos-manager", "{k}");
    }
    // The fan: steamos-manager's FanControl1 before the provider's FanMode1.
    assert_eq!(knob(&s, Knob::Fan).backend, "steamos-manager");
    // Then power-profiles-daemon, then the provider.
    assert_eq!(knob(&s, Knob::Energy).backend, "ppd");
    for k in [Knob::Boost, Knob::CpuLimits, Knob::SocBalance, Knob::GpuRange, Knob::ChargeBehaviour, Knob::PackagePower]
    {
        assert_eq!(knob(&s, k).backend, "provider", "{k}");
    }
    // EPP stays with power-profiles-daemon while it runs.
    assert_eq!(knob(&s, Knob::Epp).backend, "none");
    assert_eq!(knob(&s, Knob::GpuPowerProfile).backend, "none", "steamos-manager does not offer it here");
    let p = s.provider.expect("provider");
    assert_eq!(p.bus_name, b.hw1_conn.unique_name().unwrap().as_str(), "the connection that serves it");
    assert_eq!((p.name.as_str(), p.version.as_str(), p.device.as_str()), ("fake-hw", "1.0.0", "onexplayer-3"));
    assert_eq!(p.api, "1");

    let health: Health = serde_json::from_value(home.request("health", json!({})).await.unwrap()).unwrap();
    let hw = health.hardware;
    assert_eq!(hw.steamos_manager, Presence::Present);
    assert_eq!(hw.ppd, PpdPresence::Present);
    assert!(hw.provider.is_some());
    let tdp_if = hw.interfaces.iter().find(|i| i.name == "TdpLimit1").expect("TdpLimit1");
    assert_eq!((tdp_if.backend, tdp_if.owner.as_deref()), (Backend::Remote, Some(HW1_TDP)));
    let gpu_if = hw.interfaces.iter().find(|i| i.name == "GpuPerformanceLevel1").expect("GpuPerformanceLevel1");
    assert_eq!((gpu_if.backend, gpu_if.owner.as_deref()), (Backend::Local, None));
    assert_eq!(hw.knobs.len(), Knob::ALL.len());
    h.shutdown().await;
}

#[tokio::test]
async fn hostd_follows_d_bus_signals() {
    let Some(mut b) = buses().await else { return };
    let h = start(&b, false, |_| {}).await;
    let mut home = h.connect(ClientKind::Home).await;
    let mut sub = h.ctx().subscribe("hardware-bus-test");

    // Steam moves its TDP slider: reported, never written back (Steam-owned, last writer wins).
    b.som.steam_sets_tdp(20).await;
    assert!(pushed(&mut home, Knob::Tdp).await, "hardware.changed for the TDP");
    event(&mut sub, |e| plugin_change(e, Knob::Tdp, ChangeReason::Changed)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(b.som.lock().tdp, 20);
    assert!(b.som.lock().log.is_empty(), "hostd wrote nothing: {:?}", b.som.lock().log);

    // Another program changes the governor.
    b.som.other_sets_governor("powersave").await;
    assert!(pushed(&mut home, Knob::Governor).await, "hardware.changed for the governor");
    assert!(b.som.lock().log.is_empty());

    // logind: suspend and resume reach plugins as session events.
    b.logind.prepare_for_sleep(true).await.unwrap();
    event(&mut sub, |e| matches!(e, Event::Plugin(HostEvent::SessionSuspend))).await;
    b.logind.prepare_for_sleep(false).await.unwrap();
    event(&mut sub, |e| matches!(e, Event::Plugin(HostEvent::SessionResume))).await;

    // The provider reports another writer.
    b.hw1.override_knob("boost");
    b.provider_flush().await;
    event(&mut sub, |e| plugin_change(e, Knob::Boost, ChangeReason::Overridden)).await;
    assert!(pushed(&mut home, Knob::Boost).await);

    // power-profiles-daemon exits: energy is unavailable, EPP falls to the provider.
    b.stop_ppd().await;
    event(&mut sub, |e| plugin_change(e, Knob::Energy, ChangeReason::Unavailable)).await;
    event(&mut sub, |e| plugin_change(e, Knob::Epp, ChangeReason::Available)).await;
    let s = state(&mut home).await;
    assert_eq!(knob(&s, Knob::Energy).backend, "none");
    assert_eq!(knob(&s, Knob::Epp).backend, "provider");
    let health: Health = serde_json::from_value(home.request("health", json!({})).await.unwrap()).unwrap();
    assert_eq!(health.hardware.ppd, PpdPresence::Absent);
    h.shutdown().await;
}

// ---------------------------------------------------------------------------------------------
// A plugin in the native runtime
// ---------------------------------------------------------------------------------------------

const MAIN: &str = r##"
const b = globalThis.__bathys;
const ACTIONS = {
  "h:1": ["system.tdp.set", { watts: 12 }],
  "h:2": ["system.cpuGovernor.set", { governor: "performance" }],
  "h:3": ["system.fan.set", { mode: "firmware" }],
  "h:4": ["system.fan.set", { mode: "os" }],
  "h:5": ["system.tdp.set", { watts: 15 }],
  "h:6": ["system.tdp.set", { watts: 99 }],
  "h:7": ["system.hardware.get", {}],
  "h:8": ["system.tdp.get", {}],
  "h:9": ["system.energy.set", { profile: "performance" }],
};
const n = {};
function run(handler, tag) {
  const [method, params] = ACTIONS[handler];
  n[tag] = (n[tag] || 0) + 1;
  const name = tag + "#" + n[tag];
  b.call(method, params).then(
    (ok) => b.log("info", "RESULT " + name + " " + JSON.stringify({ ok })),
    (e) => b.log("info", "RESULT " + name + " " + JSON.stringify({ err: e.code, msg: String(e.message) })));
}
b.onInvoke(async (m, p) => {
  switch (m) {
    case "render":
      return { type: "panel", children: Object.keys(ACTIONS).map((h) => ({ type: "button", label: h, onClick: h })) };
    case "ui.event": run(p.handler, p.handler); return {};
    case "command": run("h:1", "cmd"); return {};
    case "event": b.log("info", "EVENT " + p.name + " " + JSON.stringify(p.payload)); return {};
  }
  return {};
});
"##;

async fn install(h: &Harness, id: &str) -> PluginId {
    let m = manifest(
        id,
        json!({
            "name": if id.ends_with("alpha") { "Alpha Tuner" } else { "Beta Tuner" },
            "permissions": ["system.info", "system.performance", "system.fan"],
            "events": ["hardware.changed"],
            "contributes": {"panels": [{"id": "main", "title": "Main"}], "commands": [{"id": "tdp", "title": "TDP"}]}
        }),
    );
    let dir = h.write_plugin(id.rsplit('.').next().unwrap(), &m, MAIN, &[]);
    h.install_dir(&dir).await
}

async fn logs(h: &Harness, id: &PluginId) -> Vec<String> {
    h.ctx().svc().supervisor.logs(id, Some(2000)).unwrap().into_iter().map(|e| e.msg).collect()
}

/// The plugin's `RESULT <name> {…}` line.
async fn result(h: &Harness, id: &PluginId, name: &str) -> Value {
    let prefix = format!("RESULT {name} ");
    for _ in 0..200 {
        if let Some(r) = logs(h, id).await.iter().find_map(|m| m.strip_prefix(&prefix).map(str::to_owned)) {
            return serde_json::from_str(&r).unwrap();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no {prefix:?} line: {:#?}", logs(h, id).await);
}

async fn open(c: &mut Client, id: &PluginId) -> u64 {
    let v =
        c.request("surface.open", json!({"plugin": id, "surface": "panel", "id": "main", "ctx": {}})).await.unwrap();
    v["inst"].as_u64().unwrap()
}

async fn click(c: &mut Client, id: &PluginId, inst: u64, handler: &str) {
    c.request("ui.event", json!({"plugin": id, "surface": "panel", "id": "main", "inst": inst, "handler": handler}))
        .await
        .unwrap();
}

/// Space writes out under the broker's `system.*.set` rate (2/s).
async fn pace() {
    tokio::time::sleep(Duration::from_millis(600)).await;
}

#[tokio::test]
async fn a_plugin_writes_knobs_through_the_broker_with_host_confirms() {
    let Some(b) = buses().await else { return };
    // Another TDP daemon is registered as steamos-manager's TdpLimit1 remote and runs.
    let other = zbus::connection::Builder::address(b.system.address.as_str()).unwrap().build().await.unwrap();
    other.request_name(LOCAL_TDP).await.unwrap();
    let h = start(&b, true, local_tdp_remote).await;
    let alpha = install(&h, "io.example.hw.alpha").await;
    let beta = install(&h, "io.example.hw.beta").await;
    let mut home = h.connect(ClientKind::Home).await;

    // A command is no open surface: steamos-manager writes need one (§11.2).
    home.request("command.run", json!({"plugin": alpha, "id": "tdp"})).await.unwrap();
    let r = result(&h, &alpha, "cmd#1").await;
    assert_eq!(r["err"], json!("EPERM"), "{r}");
    assert!(b.som.lock().log.is_empty());
    pace().await;

    let a = open(&mut home, &alpha).await;
    // Bounds: the backend's range ∩ the device table, out of range is EINVAL (never clamped).
    click(&mut home, &alpha, a, "h:8").await;
    let r = result(&h, &alpha, "h:8#1").await;
    assert_eq!(
        (r["ok"]["watts"].clone(), r["ok"]["min"].clone(), r["ok"]["max"].clone()),
        (json!(25), json!(5), json!(35)),
        "{r}"
    );
    click(&mut home, &alpha, a, "h:6").await;
    let r = result(&h, &alpha, "h:6#1").await;
    assert_eq!(r["err"], json!("EINVAL"), "{r}");
    assert!(b.som.lock().log.is_empty(), "nothing was written");
    pace().await;

    // A Steam-owned knob from an open surface: written and read back.
    click(&mut home, &alpha, a, "h:1").await;
    let r = result(&h, &alpha, "h:1#1").await;
    assert_eq!(r["ok"], json!({}), "{r}");
    assert_eq!(b.som.lock().tdp, 12);
    pace().await;

    // A leased knob: the first writer holds it; another plugin gets EBUSY naming the holder.
    click(&mut home, &alpha, a, "h:2").await;
    assert_eq!(result(&h, &alpha, "h:2#1").await["ok"], json!({}));
    assert_eq!(b.som.lock().governor, "performance");
    let s = state(&mut home).await;
    assert_eq!(knob(&s, Knob::Governor).lease.as_ref(), Some(&alpha));
    let bi = open(&mut home, &beta).await;
    click(&mut home, &beta, bi, "h:2").await;
    let r = result(&h, &beta, "h:2#1").await;
    assert_eq!(r["err"], json!("EBUSY"), "{r}");
    assert!(r["msg"].as_str().unwrap().contains("leased by Alpha Tuner"), "{r}");
    pace().await;

    // The fan: a host-drawn confirm on Home, answerable only after its input delay.
    click(&mut home, &alpha, a, "h:3").await;
    let d = home.push_named("dialog.open", WAIT).await.expect("hardware confirm");
    assert_eq!(d.p["kind"], json!("hardware"));
    assert_eq!(d.p["knob"], json!("fan"));
    assert_eq!(d.p["plugin"], json!(alpha));
    assert_eq!(d.p["title"], json!("Change the fan mode?"));
    let dialog_id = d.p["dialogId"].clone();
    assert_code(home.request("dialog.answer", json!({"dialogId": dialog_id, "value": true})).await, ErrorCode::Einval);
    assert_eq!(b.som.lock().fan, 1, "nothing written while the confirm is open");
    tokio::time::sleep(Duration::from_millis(1100)).await;
    home.request("dialog.answer", json!({"dialogId": dialog_id, "value": true})).await.unwrap();
    assert_eq!(result(&h, &alpha, "h:3#1").await["ok"], json!({}));
    assert_eq!(b.som.lock().fan, 0, "FanControlState 0: firmware control");
    pace().await;
    // Back to the default needs no confirm; the confirm is remembered for this version.
    click(&mut home, &alpha, a, "h:4").await;
    assert_eq!(result(&h, &alpha, "h:4#1").await["ok"], json!({}));
    assert_eq!(b.som.lock().fan, 1);
    pace().await;
    click(&mut home, &alpha, a, "h:3").await;
    assert_eq!(result(&h, &alpha, "h:3#2").await["ok"], json!({}));
    assert_eq!(b.som.lock().fan, 0);
    assert!(home.push_named("dialog.open", Duration::from_millis(200)).await.is_none(), "no second confirm");
    pace().await;

    // Read-back: the write is accepted but never takes; the error names the remote that
    // answers TdpLimit1 and the conflict table's co-writer.
    b.som.lock().drop_tdp = true;
    click(&mut home, &alpha, a, "h:5").await;
    let r = result(&h, &alpha, "h:5#1").await;
    assert_eq!(r["err"], json!("EBUSY"), "{r}");
    let msg = r["msg"].as_str().unwrap();
    assert!(msg.contains("not applied") && msg.contains(&format!("steamos-manager-remote:{LOCAL_TDP}")), "{msg}");
    let s = state(&mut home).await;
    let tdp = knob(&s, Knob::Tdp);
    assert_eq!(tdp.backend, format!("steamos-manager-remote:{LOCAL_TDP}"));
    assert!(tdp.co_writers.iter().any(|c| c == &format!("som-remote:{LOCAL_TDP}")), "{tdp:?}");
    b.som.lock().drop_tdp = false;

    // Another writer changes the leased governor: the holder hears it, hostd does not fight.
    b.som.other_sets_governor("powersave").await;
    for _ in 0..200 {
        if logs(&h, &alpha).await.iter().any(|m| m.starts_with("EVENT hardware.changed") && m.contains("governor")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let l = logs(&h, &alpha).await;
    let ev = l.iter().find(|m| m.starts_with("EVENT hardware.changed") && m.contains("governor")).expect("event");
    assert!(ev.contains("\"reason\":\"changed\""), "{ev}");
    assert!(knob(&state(&mut home).await, Knob::Governor).overridden);

    // An energy hold: polkit refuses first (ENOTSUP, health says so), then it is held.
    b.ppd.lock().deny_holds = true;
    click(&mut home, &alpha, a, "h:9").await;
    let r = result(&h, &alpha, "h:9#1").await;
    assert_eq!(r["err"], json!("ENOTSUP"), "{r}");
    let health: Health = serde_json::from_value(home.request("health", json!({})).await.unwrap()).unwrap();
    assert_eq!(health.hardware.ppd, PpdPresence::Unauthorized);
    b.ppd.lock().deny_holds = false;
    tokio::time::sleep(Duration::from_millis(1100)).await; // the energy rate
    click(&mut home, &alpha, a, "h:9").await;
    assert_eq!(result(&h, &alpha, "h:9#2").await["ok"], json!({}));
    assert_eq!(b.ppd.active(), "performance");
    assert_eq!(b.ppd.lock().holds.len(), 1);
    let health: Health = serde_json::from_value(home.request("health", json!({})).await.unwrap()).unwrap();
    assert_eq!(health.hardware.ppd, PpdPresence::Present);

    // Disabling the holder ends its leases: the fan it set returns to the default, its energy
    // hold is released, the governor someone else changed since stays.
    home.request("plugin.disable", json!({"id": alpha})).await.unwrap();
    for _ in 0..200 {
        if b.som.lock().fan == 1 && b.ppd.lock().holds.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert_eq!(b.som.lock().fan, 1, "the fan is restored");
    assert!(b.ppd.lock().holds.is_empty(), "the energy hold is released");
    assert_eq!(b.som.lock().governor, "powersave", "never fight another writer");
    let s = state(&mut home).await;
    assert_eq!(knob(&s, Knob::Governor).lease, None);
    assert_eq!(knob(&s, Knob::Fan).lease, None);
    let writes = b.som.lock().log.clone();
    assert_eq!(writes.iter().filter(|w| w.starts_with("CpuScalingGovernor=")).count(), 1, "{writes:?}");
    drop(other);
    h.shutdown().await;
}
