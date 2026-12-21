// SPDX-License-Identifier: GPL-2.0-or-later
//! Service-level tests of M5 against bathys-system's in-memory fakes, with a scripted supervisor
//! (open surfaces, the Home dialog target) and dialog service (the user's answer), and real
//! plugins installed through the registry and the fake store.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use bathys_proto::api::{
    CommandRunParams, DialogAnswerParams, DialogOpenPush, IsolationReport, KernelHealth, LinkOpenParams, LogEntry,
    MenuRunParams, SurfaceCloseParams, SurfaceOpenParams, SurfaceOpenResult, UiEventParams, UiSettingParams,
};
use bathys_proto::hardware::{ChangeReason, Knob};
use bathys_proto::rpc::broker::Opened;
use bathys_proto::rpc::HostEvent;
use bathys_system::bluez::FakeBluetooth;
use bathys_system::gamescope::looks::{identity_cube, FakeLooks};
use bathys_system::hw1::FakeHw1;
use bathys_system::logind::SleepEvent;
use bathys_system::power_profiles::FakePowerProfiles;
use bathys_system::steamos_manager::{FakeCall, FakeHardware, HwInterface};

use super::*;
use crate::broker::Dialogs;
use crate::events::{Event, Received, Subscription};
use crate::registry::{fake_store::FakeStore, RegistryConfig, StoreBackend};
use crate::supervisor::{DialogTarget, Supervisor};
use crate::types::{ConnId, ErrorCode, PluginCtx, RpcError, RunId, RuntimeStatus, SurfaceRef};

// ---------------------------------------------------------------------------------------------
// Test doubles
// ---------------------------------------------------------------------------------------------

#[derive(Default)]
struct TestSupervisor {
    open: Mutex<BTreeSet<PluginId>>,
    home: Mutex<BTreeSet<PluginId>>,
}

impl TestSupervisor {
    fn open(&self, p: &PluginId, home: bool) {
        self.open.lock().unwrap().insert(p.clone());
        if home {
            self.home.lock().unwrap().insert(p.clone());
        }
    }
}

fn nope<T>() -> RpcResult<T> {
    Err(RpcError::new(ErrorCode::Enotsup, "test supervisor"))
}

#[async_trait]
impl Component for TestSupervisor {}

#[async_trait]
impl Supervisor for TestSupervisor {
    async fn open_surface(&self, _: ConnId, _: &SurfaceOpenParams) -> RpcResult<SurfaceOpenResult> {
        nope()
    }
    async fn close_surface(&self, _: ConnId, _: &SurfaceCloseParams) -> RpcResult<()> {
        nope()
    }
    async fn ui_event(&self, _: ConnId, _: &UiEventParams) -> RpcResult<()> {
        nope()
    }
    async fn ui_setting(&self, _: ConnId, _: &UiSettingParams) -> RpcResult<()> {
        nope()
    }
    async fn link_open(&self, _: ConnId, _: &LinkOpenParams) -> RpcResult<Opened> {
        nope()
    }
    async fn run_command(&self, _: ConnId, _: &CommandRunParams) -> RpcResult<()> {
        nope()
    }
    async fn run_menu(&self, _: ConnId, _: &MenuRunParams) -> RpcResult<()> {
        nope()
    }
    async fn deliver_event(&self, _: &HostEvent) {}
    fn is_open(&self, _: &SurfaceRef) -> bool {
        false
    }
    fn has_open_surface(&self, p: &PluginId) -> bool {
        self.open.lock().unwrap().contains(p)
    }
    fn has_home_or_overlay_surface(&self, p: &PluginId) -> bool {
        self.home.lock().unwrap().contains(p)
    }
    fn dialog_target(&self, p: &PluginId, which: DialogTarget) -> Option<ConnId> {
        let home = self.home.lock().unwrap().contains(p);
        match which {
            DialogTarget::HomeOrOverlay => home.then_some(ConnId(7)),
            DialogTarget::AnyRenderer => self.open.lock().unwrap().contains(p).then_some(ConnId(7)),
        }
    }
    async fn refresh(&self, _: &SurfaceRef) -> RpcResult<()> {
        nope()
    }
    async fn open_modal(&self, _: &SurfaceRef, _: Value) -> RpcResult<String> {
        nope()
    }
    async fn close_modal(&self, _: &PluginId, _: &str) -> RpcResult<()> {
        nope()
    }
    fn set_subscriptions(&self, _: &PluginId, _: Vec<String>) -> RpcResult<()> {
        Ok(())
    }
    fn status(&self, _: &PluginId) -> RuntimeStatus {
        RuntimeStatus::default()
    }
    fn logs(&self, _: &PluginId, _: Option<u32>) -> RpcResult<Vec<LogEntry>> {
        Ok(Vec::new())
    }
    fn last_isolation(&self) -> Option<IsolationReport> {
        None
    }
    fn kernel(&self) -> KernelHealth {
        KernelHealth { landlock_abi: None, lsm: Vec::new(), userns: false }
    }
    fn delivered_media(&self, _: &PluginId, _: &str) -> bool {
        false
    }
    fn delivered_data_url(&self, _: &PluginId, _: &str) -> Option<String> {
        None
    }
    async fn stop_plugin(&self, _: &PluginId, _: DeactivateReason) {}
    async fn clear_suspension(&self, _: &PluginId) {}
}

/// Answers every dialog with `answer` and records it.
struct TestDialogs {
    answer: Mutex<Option<bool>>,
    shown: Mutex<Vec<(ConnId, DialogOpenPush)>>,
}

impl TestDialogs {
    fn new() -> TestDialogs {
        TestDialogs { answer: Mutex::new(Some(true)), shown: Mutex::new(Vec::new()) }
    }
    fn answer(&self, a: Option<bool>) {
        *self.answer.lock().unwrap() = a;
    }
    fn count(&self) -> usize {
        self.shown.lock().unwrap().len()
    }
    fn last(&self) -> DialogOpenPush {
        self.shown.lock().unwrap().last().unwrap().1.clone()
    }
}

#[async_trait]
impl Dialogs for TestDialogs {
    async fn show(&self, target: ConnId, dialog: DialogOpenPush) -> RpcResult<Option<bool>> {
        self.shown.lock().unwrap().push((target, dialog));
        Ok(*self.answer.lock().unwrap())
    }
    fn answer(&self, _: ConnId, _: &DialogAnswerParams) -> RpcResult<()> {
        Ok(())
    }
    fn has_open(&self, _: &PluginId) -> bool {
        false
    }
    fn close_for_plugin(&self, _: &PluginId) {}
}

// ---------------------------------------------------------------------------------------------
// The rig
// ---------------------------------------------------------------------------------------------

struct Opts {
    som: FakeHardware,
    ppd: FakePowerProfiles,
    hw1: Option<FakeHw1>,
    bluetooth: FakeBluetooth,
    safe: bool,
    game_mode: bool,
    dir: Option<tempfile::TempDir>,
}

impl Default for Opts {
    fn default() -> Opts {
        Opts {
            som: FakeHardware::steam_deck(),
            ppd: FakePowerProfiles::new(),
            hw1: None,
            bluetooth: FakeBluetooth::new(),
            safe: false,
            game_mode: false,
            dir: None,
        }
    }
}

struct Rig {
    dir: Option<tempfile::TempDir>,
    ctx: HostCtx,
    som: FakeHardware,
    ppd: FakePowerProfiles,
    hw1: Option<FakeHw1>,
    looks: FakeLooks,
    sleep: FakeSleep,
    sup: Arc<TestSupervisor>,
    dialogs: Arc<TestDialogs>,
    store: FakeStore,
    events: Mutex<Subscription>,
}

fn fast() -> HardwareTiming {
    HardwareTiming {
        read_back: Duration::from_millis(300),
        read_back_poll: Duration::from_millis(10),
        power_poll: Duration::from_millis(20),
        ac_debounce: Duration::from_millis(60),
        resume_delay: Duration::from_millis(60),
        fake_poll: Duration::from_millis(15),
        refresh: Duration::from_secs(3600),
    }
}

fn root_of(dir: &Path) -> PathBuf {
    dir.join("sys-root")
}

fn put(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, text).unwrap();
}

fn battery(root: &Path, percent: u8, ac: bool) {
    put(root, "sys/class/power_supply/BAT0/type", "Battery\n");
    put(root, "sys/class/power_supply/BAT0/capacity", &format!("{percent}\n"));
    put(root, "sys/class/power_supply/BAT0/status", if ac { "Charging\n" } else { "Discharging\n" });
    put(root, "sys/class/power_supply/ADP0/type", "Mains\n");
    put(root, "sys/class/power_supply/ADP0/online", if ac { "1\n" } else { "0\n" });
}

/// A context like `testing::ctx`, optionally in safe mode.
fn test_ctx(root: &Path, safe: bool) -> HostCtx {
    crate::testing::bare_ctx(root, safe)
}

impl Rig {
    async fn new(o: Opts) -> Rig {
        let dir = o.dir.unwrap_or_else(|| tempfile::tempdir().unwrap());
        let root = root_of(dir.path());
        std::fs::create_dir_all(&root).unwrap();
        if !root.join("sys/class/power_supply/BAT0").exists() {
            battery(&root, 60, false);
        }
        let sup = Arc::new(TestSupervisor::default());
        let dialogs = Arc::new(TestDialogs::new());
        let looks = FakeLooks::new();
        let sleep = FakeSleep::new();
        let paths = bathys_proto::paths::Paths::under(dir.path());
        let store = FakeStore::new(paths.clone());
        let cfg = HardwareConfig {
            backends: HardwareBackends::Fake {
                steamos: o.som.clone(),
                energy: o.ppd.clone(),
                hw1: o.hw1.clone(),
                looks: looks.clone(),
                sleep: sleep.clone(),
                bluetooth: o.bluetooth.clone(),
            },
            fs_root: root,
            home: Some(dir.path().join("home")),
            timing: fast(),
        };
        if o.game_mode {
            std::fs::create_dir_all(dir.path().join("run")).unwrap();
            std::fs::write(dir.path().join("run/gamescope-environment"), "GAMESCOPE_WAYLAND_DISPLAY=gamescope-0\n")
                .unwrap();
        }
        let ctx = test_ctx(dir.path(), o.safe);
        let mut svc = crate::Services::build(&ctx, crate::HostConfig::fake(paths.clone()));
        svc.supervisor = sup.clone();
        svc.dialogs = dialogs.clone();
        svc.registry = crate::registry::build(
            &ctx,
            RegistryConfig { store: Arc::new(store.clone()), ..RegistryConfig::fake(&paths) },
        );
        svc.hardware = super::build(&ctx, cfg);
        ctx.set_services(svc);
        ctx.svc().registry.reload().await.unwrap();
        let events = Mutex::new(ctx.subscribe("test"));
        ctx.svc().hardware.start().await.unwrap();
        Rig { dir: Some(dir), ctx, som: o.som, ppd: o.ppd, hw1: o.hw1, looks, sleep, sup, dialogs, store, events }
    }

    fn root(&self) -> PathBuf {
        root_of(self.dir.as_ref().unwrap().path())
    }

    /// Leave without shutting down (a crash): leases are not ended, the record stays.
    fn crash(mut self) -> tempfile::TempDir {
        self.dir.take().unwrap()
    }

    fn hw(&self) -> Arc<dyn Hardware> {
        self.ctx.svc().hardware.clone()
    }

    async fn stop(mut self) -> tempfile::TempDir {
        self.hw().shutdown().await;
        self.dir.take().unwrap()
    }

    /// Install, grant everything requested and enable a plugin; returns its context.
    async fn install(&self, id: &str, perms: &[&str], extra: Value) -> Arc<PluginCtx> {
        self.install_version(id, "1.0.0", perms, extra).await
    }

    async fn install_version(&self, id: &str, version: &str, perms: &[&str], extra: Value) -> Arc<PluginCtx> {
        let src = self.dir.as_ref().unwrap().path().join("src").join(format!("{id}-{version}"));
        std::fs::create_dir_all(src.join("assets")).unwrap();
        let mut m = json!({
            "manifestVersion": 1, "id": id, "name": format!("Plugin {}", id.rsplit('.').next().unwrap()),
            "version": version, "description": "A hardware test plugin.", "api": "^1.1", "permissions": perms,
        });
        if let (Value::Object(m), Value::Object(e)) = (&mut m, extra) {
            m.extend(e);
        }
        std::fs::write(src.join("manifest.json"), serde_json::to_vec(&m).unwrap()).unwrap();
        std::fs::write(src.join("main.js"), "").unwrap();
        std::fs::write(src.join("assets/warm.cube"), identity_cube(2)).unwrap();
        let staged = self.store.open_file(&src).await.expect("package");
        let man = staged.manifest.clone();
        self.store.install(&staged).await.expect("install");
        self.store.set_current(&man.id, &man.version).await.expect("current");
        self.ctx
            .state()
            .update(|d| {
                d.set_consent(&man.id, &man.version, man.permissions.clone());
                d.set_enabled(&man.id, true);
                Ok(())
            })
            .unwrap();
        self.ctx.svc().registry.reload().await.unwrap();
        self.ctx.svc().registry.get(&man.id).expect("installed").ctx
    }

    async fn call(&self, p: &Arc<PluginCtx>, method: &str, params: Value) -> RpcResult<Value> {
        let normalized = bathys_proto::rpc::broker::normalize_params(method, &params)?;
        let call = CallCtx { plugin: p.clone(), run: RunId(1), call_id: 1 };
        let v = self.hw().call(&call, method, &normalized).await?;
        bathys_proto::rpc::broker::normalize_result(method, &v)
    }

    /// Drain the bus: hardware.changed reasons per knob.
    fn changes(&self) -> Vec<(Knob, ChangeReason)> {
        let mut out = Vec::new();
        let mut s = self.events.lock().unwrap();
        while let Some(r) = s.try_recv() {
            if let Received::Event(Event::Plugin(HostEvent::HardwareChanged { knob, reason })) = r {
                out.push((knob, reason));
            }
        }
        out
    }

    fn plugin_events(&self) -> Vec<HostEvent> {
        let mut out = Vec::new();
        let mut s = self.events.lock().unwrap();
        while let Some(r) = s.try_recv() {
            if let Received::Event(Event::Plugin(e)) = r {
                out.push(e);
            }
        }
        out
    }
}

async fn eventually(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..300 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for: {what}");
}

fn code(r: RpcResult<Value>) -> ErrorCode {
    r.expect_err("expected an error").code
}

const PERF: &[&str] = &["system.performance", "system.info"];

// ---------------------------------------------------------------------------------------------
// Steam-owned knobs, bounds, surfaces, read-back
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn steam_owned_knobs_need_a_surface_are_never_clamped_and_last_writer_wins() {
    let r = Rig::new(Opts::default()).await;
    let a = r.install("io.example.hw.a", PERF, json!({})).await;
    let b = r.install("io.example.hw.b", PERF, json!({})).await;
    assert_eq!(r.call(&a, "system.tdp.get", json!({})).await.unwrap(), json!({"watts": 15, "min": 3, "max": 15}));
    assert_eq!(code(r.call(&a, "system.tdp.set", json!({"watts": 10})).await), ErrorCode::Eperm, "no open surface");
    r.sup.open(&a.id, false);
    r.sup.open(&b.id, false);
    assert_eq!(code(r.call(&a, "system.tdp.set", json!({"watts": 16})).await), ErrorCode::Einval);
    assert_eq!(code(r.call(&a, "system.tdp.set", json!({"watts": 2})).await), ErrorCode::Einval);
    assert!(r.som.calls().is_empty(), "nothing written for out-of-range values");
    r.call(&a, "system.tdp.set", json!({"watts": 10})).await.unwrap();
    r.call(&b, "system.tdp.set", json!({"watts": 12})).await.unwrap();
    assert_eq!(r.som.calls(), vec![FakeCall::SetTdp(10), FakeCall::SetTdp(12)], "no lease: the last writer wins");
    let view = r.call(&a, "system.hardware.get", json!({})).await.unwrap();
    let tdp = view["knobs"].as_array().unwrap().iter().find(|k| k["knob"] == "tdp").unwrap().clone();
    assert_eq!(tdp["owner"], "steam");
    assert_eq!(tdp["backend"], "steamos-manager");
    assert!(tdp.get("lease").is_none());
    assert_eq!(tdp["lastReadBack"], "ok");
    // Steam writes the knob afterwards: hostd notices, reports `changed`, never re-asserts.
    let _ = r.changes();
    r.som.clone().with_tdp(bathys_system::steamos_manager::TdpState { watts: 7, min: 3, max: 15 });
    eventually("changed reported", || r.changes().contains(&(Knob::Tdp, ChangeReason::Changed))).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(r.som.calls().len(), 2, "hostd never re-asserts a Steam-owned knob");
    // Other Steam-owned knobs through the same checks.
    r.call(&a, "system.gpu.set", json!({"level": "manual", "clockMhz": 800})).await.unwrap();
    assert_eq!(
        code(r.call(&a, "system.gpu.set", json!({"level": "manual", "clockMhz": 100})).await),
        ErrorCode::Einval
    );
    assert_eq!(code(r.call(&a, "system.gpu.set", json!({"level": "turbo"})).await), ErrorCode::Einval);
    assert_eq!(
        code(r.call(&a, "system.profile.get", json!({})).await),
        ErrorCode::Enotsup,
        "the Deck has no platform profile"
    );
    assert_eq!(code(r.call(&a, "system.cpuBoost.set", json!({"enabled": true})).await), ErrorCode::Enotsup);
    r.call(&a, "system.gpu.powerProfile.set", json!({"profile": "video"})).await.unwrap();
    r.stop().await;
}

#[tokio::test]
async fn a_write_that_does_not_read_back_is_ebusy_naming_the_owner() {
    let som = FakeHardware::steam_deck().relay(HwInterface::TdpLimit1, Some("local.oxp3.Tdp"));
    let r = Rig::new(Opts { som: som.clone(), ..Opts::default() }).await;
    let a = r.install("io.example.hw.rb", PERF, json!({})).await;
    r.sup.open(&a.id, false);
    som.drop_writes(HwInterface::TdpLimit1, true);
    let _ = r.changes();
    let e = r.call(&a, "system.tdp.set", json!({"watts": 9})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Ebusy);
    assert!(e.message.contains("steamos-manager-remote:local.oxp3.Tdp"), "{}", e.message);
    assert!(r.changes().contains(&(Knob::Tdp, ChangeReason::NotApplied)));
    let st = r.hw().state().await.unwrap();
    let k = st.knobs.iter().find(|k| k.knob == Knob::Tdp).unwrap();
    assert_eq!(k.last_read_back, Some(bathys_proto::rpc::broker::ReadBack::Mismatch));
    assert_eq!(k.backend, "steamos-manager-remote:local.oxp3.Tdp");
    // The non-Hw1 remote is a blocking conflict.
    let c = r.call(&a, "system.power.conflicts", json!({})).await.unwrap();
    assert!(c.as_array().unwrap().iter().any(|x| x["id"] == "som-remote:local.oxp3.Tdp" && x["kind"] == "blocks"));
    r.stop().await;
}

#[tokio::test]
async fn charge_limit_floor_and_confirm_below_80() {
    let r = Rig::new(Opts::default()).await;
    let a = r.install("io.example.hw.charge", &["system.battery"], json!({})).await;
    assert_eq!(
        r.call(&a, "system.chargeLimit.get", json!({})).await.unwrap(),
        json!({"percent": 100, "min": 20, "max": 100})
    );
    r.sup.open(&a.id, false);
    assert_eq!(
        code(r.call(&a, "system.chargeLimit.set", json!({"percent": 15})).await),
        ErrorCode::Einval,
        "hard 20 % floor"
    );
    r.call(&a, "system.chargeLimit.set", json!({"percent": 85})).await.unwrap();
    assert_eq!(r.dialogs.count(), 0, "80 and above need no confirm");
    let e = r.call(&a, "system.chargeLimit.set", json!({"percent": 60})).await.unwrap_err();
    assert_eq!((e.code, e.message.contains("confirm in Bathysphere Home")), (ErrorCode::Ebusy, true));
    r.sup.open(&a.id, true);
    r.call(&a, "system.chargeLimit.set", json!({"percent": 60})).await.unwrap();
    assert_eq!(r.dialogs.count(), 1);
    assert_eq!(r.dialogs.last().knob, Some(Knob::ChargeLimit));
    r.call(&a, "system.chargeLimit.set", json!({"percent": 55})).await.unwrap();
    assert_eq!(r.dialogs.count(), 1, "remembered for this version");
    assert!(r.som.calls().contains(&FakeCall::SetChargeLimit(55)));
    assert!(r.som.calls().contains(&FakeCall::SetChargeLimit(85)));
    r.stop().await;
}

// ---------------------------------------------------------------------------------------------
// Leases and restore
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn governor_lease_ebusy_and_restore_only_while_ours() {
    let r = Rig::new(Opts::default()).await;
    let a = r.install("io.example.hw.ga", PERF, json!({})).await;
    let b = r.install("io.example.hw.gb", PERF, json!({})).await;
    r.sup.open(&a.id, false);
    r.sup.open(&b.id, false);
    r.call(&a, "system.cpuGovernor.set", json!({"governor": "performance"})).await.unwrap();
    let e = r.call(&b, "system.cpuGovernor.set", json!({"governor": "powersave"})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Ebusy);
    assert!(e.message.contains("Plugin ga"), "names the holder: {}", e.message);
    // The record of the value before the first write is persisted.
    let file = std::fs::read_to_string(r.ctx.paths().hardware_file()).unwrap();
    assert!(file.contains("schedutil") && file.contains("performance"), "{file}");
    r.call(&a, "system.cpuGovernor.set", json!({"governor": "ondemand"})).await.unwrap();
    let _ = r.changes();
    r.call(&a, "system.hardware.release", json!({})).await.unwrap();
    assert_eq!(
        r.som.calls().last(),
        Some(&FakeCall::SetGovernor("schedutil".into())),
        "restored the value before the first write"
    );
    assert!(r.changes().contains(&(Knob::Governor, ChangeReason::LeaseEnded)));
    r.call(&b, "system.cpuGovernor.set", json!({"governor": "powersave"})).await.unwrap();
    // Someone else changes it: the lease end does not overwrite their value.
    r.som.clone().with_governor(bathys_system::steamos_manager::GovernorState {
        governor: "conservative".into(),
        available: ["conservative", "ondemand", "userspace", "powersave", "performance", "schedutil"]
            .map(String::from)
            .to_vec(),
    });
    let mut seen = false;
    for _ in 0..300 {
        if r.hw().state().await.unwrap().knobs.iter().any(|k| k.knob == Knob::Governor && k.overridden) {
            seen = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(seen, "hostd saw the other writer");
    let n = r.som.calls().len();
    r.hw().release(Knob::Governor).await.unwrap();
    assert_eq!(r.som.calls().len(), n, "never fight another writer");
    assert_eq!(code(r.hw().release(Knob::Tdp).await.map(|_| json!({}))), ErrorCode::Einval);
    r.stop().await;
}

#[tokio::test]
async fn energy_holds_per_plugin_and_epp_is_left_to_ppd() {
    let r = Rig::new(Opts { hw1: Some(FakeHw1::oxp3()), ..Opts::default() }).await;
    let a = r.install("io.example.hw.ea", &["system.performance", "system.power.advanced"], json!({})).await;
    r.sup.open(&a.id, false);
    r.call(&a, "system.energy.set", json!({"profile": "performance"})).await.unwrap();
    assert_eq!(r.ppd.active(), "performance");
    let e = r.call(&a, "system.energy.get", json!({})).await.unwrap();
    assert_eq!(e["held"], true);
    let e = r.call(&a, "system.epp.set", json!({"byType": {"all": "power"}})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Enotsup);
    assert!(e.message.contains("power-profiles-daemon owns EPP"), "{}", e.message);
    r.hw().plugin_deactivated(&a.id, DeactivateReason::Disabled).await;
    assert_eq!(r.ppd.active(), "balanced", "the hold is released at lease end");
    r.stop().await;
}

// ---------------------------------------------------------------------------------------------
// The Hw1 provider: bounds, confirms, reverts, take control, recognition
// ---------------------------------------------------------------------------------------------

fn no_ppd() -> Opts {
    Opts { hw1: Some(FakeHw1::oxp3()), ppd: FakePowerProfiles::absent(), som: FakeHardware::empty(), ..Opts::default() }
}

#[tokio::test]
async fn provider_knobs_bounds_and_leases() {
    let r = Rig::new(no_ppd()).await;
    let hw1 = r.hw1.clone().unwrap();
    let a = r.install("io.example.hw.pa", &["system.performance", "system.power.advanced"], json!({})).await;
    let b = r.install("io.example.hw.pb", &["system.performance", "system.power.advanced"], json!({})).await;
    r.sup.open(&a.id, false);
    r.sup.open(&b.id, false);
    let boost = r.call(&a, "system.boost.get", json!({})).await.unwrap();
    assert_eq!((boost["min"].as_f64(), boost["max"].as_f64()), (Some(5.0), Some(52.0)));
    assert_eq!(code(r.call(&a, "system.boost.set", json!({"mode": "manual", "watts": 53})).await), ErrorCode::Einval);
    assert_eq!(code(r.call(&a, "system.boost.set", json!({"mode": "manual", "watts": 30.5})).await), ErrorCode::Einval);
    assert!(hw1.writes().is_empty(), "nothing reached the provider");
    r.call(&a, "system.boost.set", json!({"mode": "manual", "watts": 30})).await.unwrap();
    assert_eq!(code(r.call(&b, "system.boost.set", json!({"mode": "manual", "watts": 20})).await), ErrorCode::Ebusy);
    r.call(&a, "system.epp.set", json!({"byType": {"all": "power"}})).await.unwrap();
    assert_eq!(
        code(r.call(&a, "system.epp.set", json!({"byType": {"all": "power", "p": "power"}})).await),
        ErrorCode::Einval
    );
    assert_eq!(code(r.call(&a, "system.socBalance.set", json!({"balance": 6, "offset": 0})).await), ErrorCode::Einval);
    r.call(&a, "system.socBalance.set", json!({"balance": 4, "offset": 1})).await.unwrap();
    assert_eq!(code(r.call(&a, "system.gpu.range.set", json!({"minMhz": 50, "maxMhz": 900})).await), ErrorCode::Einval);
    r.call(&a, "system.gpu.range.set", json!({"minMhz": 300, "maxMhz": 900})).await.unwrap();
    // minPerfPct only on AC.
    assert_eq!(code(r.call(&a, "system.cpuLimits.set", json!({"minPerfPct": 40})).await), ErrorCode::Ebusy);
    r.call(&a, "system.cpuLimits.set", json!({"maxPerfPct": 60})).await.unwrap();
    assert_eq!(code(r.call(&a, "system.cpuLimits.set", json!({"maxPerfPct": 29})).await), ErrorCode::Einval);
    // The provider is the backend; the lease is visible.
    let view = r.call(&b, "system.hardware.get", json!({})).await.unwrap();
    let k = view["knobs"].as_array().unwrap().iter().find(|k| k["knob"] == "boost").unwrap().clone();
    assert_eq!(
        (k["backend"].as_str(), k["owner"].as_str(), k["lease"].as_str()),
        (Some("provider"), Some("other"), Some("Plugin pa"))
    );
    assert_eq!(view["provider"]["state"], "ok");
    // Deactivation ends every lease and the provider restores its defaults.
    r.hw().plugin_deactivated(&a.id, DeactivateReason::Uninstalled).await;
    assert_eq!(hw1.boost_state().mode, "firmware");
    assert_eq!(hw1.soc_state().balance, 3);
    r.call(&b, "system.boost.set", json!({"mode": "follow", "offsetW": 5})).await.unwrap();
    r.stop().await;
}

#[tokio::test]
async fn fan_confirm_once_per_version_reset_and_safety_revert() {
    let r = Rig::new(no_ppd()).await;
    let hw1 = r.hw1.clone().unwrap();
    let a = r.install("io.example.hw.fan", &["system.fan"], json!({})).await;
    r.sup.open(&a.id, false);
    r.call(&a, "system.fan.set", json!({"mode": "auto"})).await.unwrap();
    assert_eq!(r.dialogs.count(), 0, "the default needs no confirm");
    assert_eq!(code(r.call(&a, "system.fan.set", json!({"mode": "max"})).await), ErrorCode::Ebusy, "no Home surface");
    assert!(!hw1.writes().iter().any(|w| w.contains("max")));
    r.sup.open(&a.id, true);
    r.dialogs.answer(Some(false));
    assert_eq!(code(r.call(&a, "system.fan.set", json!({"mode": "max"})).await), ErrorCode::Eperm, "declined");
    let d = r.dialogs.last();
    assert!(d.lines.unwrap()[0].contains("returns to Auto at 90 °C, before sleep and when Plugin fan stops"));
    r.dialogs.answer(Some(true));
    r.call(&a, "system.fan.set", json!({"mode": "max"})).await.unwrap();
    r.call(&a, "system.fan.set", json!({"mode": "quiet"})).await.unwrap();
    assert_eq!(r.dialogs.count(), 2, "remembered after the first accept");
    assert_eq!(hw1.fan_state().mode, "quiet");
    // A temperature revert while the plugin held the fan withdraws the confirm.
    hw1.revert_fan("temperature");
    eventually("revert reported", || r.changes().contains(&(Knob::Fan, ChangeReason::RevertedTemperature))).await;
    assert_eq!(r.call(&a, "system.fan.get", json!({})).await.unwrap()["reverted"], "temperature");
    r.call(&a, "system.fan.set", json!({"mode": "max"})).await.unwrap();
    assert_eq!(r.dialogs.count(), 3, "asked again after the revert");
    // Reset in Home withdraws it too; a new version asks again.
    r.hw().reset_confirm(&a.id, Some(Knob::Fan)).await.unwrap();
    r.call(&a, "system.fan.set", json!({"mode": "quiet"})).await.unwrap();
    assert_eq!(r.dialogs.count(), 4);
    let a2 = r.install_version("io.example.hw.fan", "1.1.0", &["system.fan"], json!({})).await;
    r.call(&a2, "system.fan.set", json!({"mode": "max"})).await.unwrap();
    assert_eq!(r.dialogs.count(), 5, "once per plugin version");
    assert_eq!(code(r.hw().reset_confirm(&a.id, Some(Knob::Boost)).await.map(|_| json!({}))), ErrorCode::Einval);
    r.stop().await;
}

#[tokio::test]
async fn charge_behaviour_confirm_tuned_ppd_and_a_polkit_refusal() {
    let r = Rig::new(Opts { hw1: Some(FakeHw1::oxp3()), ppd: FakePowerProfiles::new().as_tuned(), ..Opts::default() })
        .await;
    let hw1 = r.hw1.clone().unwrap();
    let a = r
        .install("io.example.hw.cb", &["system.battery", "system.performance", "system.power.advanced"], json!({}))
        .await;
    // tuned-ppd is the energy backend and owns EPP while it runs.
    let st = r.hw().state().await.unwrap();
    assert_eq!(st.knobs.iter().find(|k| k.knob == Knob::Energy).unwrap().backend, "tuned-ppd");
    assert_eq!(st.knobs.iter().find(|k| k.knob == Knob::Epp).unwrap().backend, "none");
    r.sup.open(&a.id, false);
    let e = r.call(&a, "system.epp.set", json!({"byType": {"all": "power"}})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Enotsup);
    assert!(e.message.contains("tuned-ppd owns EPP"), "{}", e.message);
    // chargeBehaviour: `auto` needs no confirm, the first other value is confirmed on Home.
    r.call(&a, "system.chargeBehaviour.set", json!({"value": "auto"})).await.unwrap();
    assert_eq!(r.dialogs.count(), 0);
    let e = r.call(&a, "system.chargeBehaviour.set", json!({"value": "inhibit-charge-awake"})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Ebusy, "no Home surface: {}", e.message);
    assert_eq!(hw1.charge_state().value, "auto", "nothing written without the confirm");
    r.sup.open(&a.id, true);
    r.dialogs.answer(Some(false));
    assert_eq!(
        code(r.call(&a, "system.chargeBehaviour.set", json!({"value": "inhibit-charge-awake"})).await),
        ErrorCode::Eperm,
        "declined"
    );
    let d = r.dialogs.last();
    assert_eq!((d.knob, d.title.as_str(), d.destructive), (Some(Knob::ChargeBehaviour), "Pause charging?", Some(true)));
    assert_eq!(hw1.charge_state().value, "auto");
    r.dialogs.answer(Some(true));
    r.call(&a, "system.chargeBehaviour.set", json!({"value": "inhibit-charge-awake"})).await.unwrap();
    assert_eq!(hw1.charge_state().value, "inhibit-charge-awake");
    assert_eq!(r.dialogs.count(), 2);
    // polkit refuses hostd's holds: ENOTSUP, and health says so until a hold works again.
    r.ppd.set_authorized(false);
    let e = r.call(&a, "system.energy.set", json!({"profile": "performance"})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Enotsup, "{}", e.message);
    assert_eq!(r.hw().health().await.ppd, bathys_proto::api::PpdPresence::Unauthorized);
    r.ppd.set_authorized(true);
    r.call(&a, "system.energy.set", json!({"profile": "performance"})).await.unwrap();
    assert_eq!(r.hw().health().await.ppd, bathys_proto::api::PpdPresence::Present);
    r.stop().await;
}

#[tokio::test]
async fn overridden_knobs_wait_for_take_control() {
    let r = Rig::new(no_ppd()).await;
    let hw1 = r.hw1.clone().unwrap();
    let a = r.install("io.example.hw.tc", &["system.power.advanced"], json!({})).await;
    r.sup.open(&a.id, false);
    r.call(&a, "system.socBalance.set", json!({"balance": 2, "offset": 0})).await.unwrap();
    hw1.override_knob("socBalance");
    eventually("overridden reported", || r.changes().contains(&(Knob::SocBalance, ChangeReason::Overridden))).await;
    let st = r.hw().state().await.unwrap();
    assert!(st.knobs.iter().any(|k| k.knob == Knob::SocBalance && k.overridden));
    r.hw().take_control(Knob::SocBalance).await.unwrap();
    let st = r.hw().state().await.unwrap();
    assert!(st.knobs.iter().any(|k| k.knob == Knob::SocBalance && !k.overridden));
    r.stop().await;
}

#[tokio::test]
async fn an_unrecognised_or_revoked_provider_is_not_used() {
    let unknown = FakeHw1::oxp3().with_identity(1, "fake-hw", "1.0.0", "steam-deck");
    let r = Rig::new(Opts { hw1: Some(unknown), ppd: FakePowerProfiles::absent(), ..Opts::default() }).await;
    let a = r.install("io.example.hw.unk", &["system.performance", "system.info"], json!({})).await;
    let e = r.call(&a, "system.boost.get", json!({})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Enotsup);
    assert!(e.message.contains("unrecognised provider"), "{}", e.message);
    let view = r.call(&a, "system.hardware.get", json!({})).await.unwrap();
    assert_eq!(view["provider"]["state"], "unrecognised");
    r.stop().await;

    let r = Rig::new(no_ppd()).await;
    let a = r.install("io.example.hw.rev", &["system.performance"], json!({})).await;
    r.call(&a, "system.boost.get", json!({})).await.unwrap();
    r.hw().set_provider_revocations(vec![("fake-hw".into(), semver::VersionReq::parse("<2.0.0").unwrap())]);
    let e = r.call(&a, "system.boost.get", json!({})).await.unwrap_err();
    assert!(e.message.contains("revoked provider"), "{}", e.message);
    assert_eq!(
        r.hw().state().await.unwrap().provider.unwrap().state,
        bathys_proto::rpc::broker::ProviderState::Revoked
    );
    r.stop().await;
}

// ---------------------------------------------------------------------------------------------
// Lease moves, permissions, safe mode, shutdown, restart
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn lease_move_needs_the_permission_and_applies_the_new_holders_rules() {
    let r = Rig::new(Opts { game_mode: true, ..no_ppd() }).await;
    let hw1 = r.hw1.clone().unwrap();
    let a = r.install("io.example.hw.ma", &["system.power.advanced"], json!({})).await;
    let b = r.install("io.example.hw.mb", &["system.power.advanced", "system.profiles"], json!({})).await;
    let c = r.install("io.example.hw.mc", &["system.info"], json!({})).await;
    r.sup.open(&a.id, false);
    r.call(&a, "system.socBalance.set", json!({"balance": 2, "offset": 0})).await.unwrap();
    assert_eq!(
        code(
            r.call(
                &b,
                "system.profiles.set",
                json!({"rules": [{"id": "x", "when": {}, "set": {"socBalance": {"balance": 5, "offset": 1}}}]})
            )
            .await
        ),
        ErrorCode::Ebusy
    );
    assert_eq!(code(r.hw().move_lease(Knob::SocBalance, &c.id).await.map(|_| json!({}))), ErrorCode::Einval);
    r.hw().move_lease(Knob::SocBalance, &b.id).await.unwrap();
    assert_eq!(hw1.soc_state().balance, 3, "the old holder's value is restored");
    r.call(
        &b,
        "system.profiles.set",
        json!({"rules": [{"id": "x", "when": {}, "set": {"socBalance": {"balance": 5, "offset": 1}}}]}),
    )
    .await
    .unwrap();
    eventually("rule applied", || hw1.soc_state().balance == 5).await;
    let p = r.call(&b, "system.profiles.get", json!({})).await.unwrap();
    assert_eq!(p["active"], json!({"rule": "x", "failed": []}));
    r.stop().await;
}

#[tokio::test]
async fn losing_the_permission_ends_the_lease() {
    let r = Rig::new(no_ppd()).await;
    let hw1 = r.hw1.clone().unwrap();
    let a = r.install("io.example.hw.lose", &["system.power.advanced"], json!({})).await;
    r.sup.open(&a.id, false);
    r.call(&a, "system.gpu.range.set", json!({"minMhz": 300, "maxMhz": 900})).await.unwrap();
    r.ctx
        .state()
        .update(|d| {
            d.set_consent(&a.id, a.version(), vec![]);
            Ok(())
        })
        .unwrap();
    r.ctx.svc().registry.reload().await.unwrap();
    r.ctx.emit(Event::PluginsChanged);
    eventually("lease ended", || hw1.gpu_range_state().min_mhz == 100).await;
    r.stop().await;
}

#[tokio::test]
async fn safe_mode_makes_no_writes_and_applies_no_rules() {
    let r = Rig::new(Opts { safe: true, game_mode: true, ..no_ppd() }).await;
    let hw1 = r.hw1.clone().unwrap();
    let a =
        r.install("io.example.hw.safe", &["system.power.advanced", "system.profiles", "system.fan"], json!({})).await;
    r.sup.open(&a.id, true);
    assert_eq!(code(r.call(&a, "system.socBalance.set", json!({"balance": 2, "offset": 0})).await), ErrorCode::Eperm);
    assert_eq!(code(r.call(&a, "system.profiles.set", json!({"rules": []})).await), ErrorCode::Eperm);
    assert_eq!(code(r.hw().take_control(Knob::Fan).await.map(|_| json!({}))), ErrorCode::Eperm);
    r.call(&a, "system.socBalance.get", json!({})).await.unwrap();
    assert!(hw1.writes().is_empty());
    r.stop().await;
}

#[tokio::test]
async fn shutdown_restores_and_a_crashed_run_is_restored_at_the_next_start() {
    let r = Rig::new(Opts::default()).await;
    let a = r.install("io.example.hw.sd", PERF, json!({})).await;
    r.sup.open(&a.id, false);
    r.call(&a, "system.cpuGovernor.set", json!({"governor": "performance"})).await.unwrap();
    let som = r.som.clone();
    let dir = r.stop().await;
    assert_eq!(som.calls().last(), Some(&FakeCall::SetGovernor("schedutil".into())), "shutdown ends the lease");

    // A run that dies while a plugin holds the governor leaves its record behind …
    let r = Rig::new(Opts { som: som.clone(), dir: Some(dir), ..Opts::default() }).await;
    let a = r.ctx.svc().registry.get(&a.id).unwrap().ctx;
    r.sup.open(&a.id, false);
    r.call(&a, "system.cpuGovernor.set", json!({"governor": "powersave"})).await.unwrap();
    let dir = r.crash();
    let file = std::fs::read_to_string(dir.path().join("state/hardware.json")).unwrap();
    assert!(file.contains("powersave") && file.contains("schedutil"), "{file}");
    // … and the next start restores it (the knob still holds the plugin's last value).
    let n = som.calls().len();
    let r = Rig::new(Opts { som: som.clone(), dir: Some(dir), ..Opts::default() }).await;
    assert_eq!(som.calls().get(n), Some(&FakeCall::SetGovernor("schedutil".into())), "restored at start");
    assert!(!std::fs::read_to_string(r.ctx.paths().hardware_file()).unwrap().contains("powersave"));
    r.stop().await;
}

// ---------------------------------------------------------------------------------------------
// Rules (§11.8)
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn rules_follow_apps_power_battery_and_resume() {
    let r = Rig::new(Opts { game_mode: true, ..no_ppd() }).await;
    let hw1 = r.hw1.clone().unwrap();
    let a = r
        .install(
            "io.example.hw.rules",
            &["system.performance", "system.power.advanced", "system.profiles", "system.fan"],
            json!({}),
        )
        .await;
    r.sup.open(&a.id, true);
    let rules = json!({"rules": [
        {"id": "game", "when": {"app": 570}, "set": {"boost": {"mode": "manual", "watts": 40}, "fan": "max"}},
        {"id": "ac", "when": {"power": "ac"}, "set": {"socBalance": {"balance": 5, "offset": 0}}},
        {"id": "low", "when": {"batteryBelow": 20}, "set": {"boost": {"mode": "manual", "watts": 10}}},
        {"id": "base", "when": {}, "set": {"gpuRange": {"minMhz": 200, "maxMhz": 1200}}}
    ]});
    r.call(&a, "system.profiles.set", rules.clone()).await.unwrap();
    assert_eq!(r.dialogs.count(), 1, "the fan rule's confirm was asked at set time");
    eventually("base rule", || hw1.gpu_range_state().max_mhz == 1200).await;
    assert_eq!(r.call(&a, "system.profiles.get", json!({})).await.unwrap()["active"]["rule"], "base");
    // App started: the app rule wins; knobs it leaves out return to their defaults.
    r.ctx.emit(Event::Plugin(HostEvent::AppStarted { appid: crate::types::AppId(570) }));
    eventually("game rule", || hw1.boost_state().watts == 40 && hw1.fan_state().mode == "max").await;
    eventually("gpu range back to default", || hw1.gpu_range_state().max_mhz == 2300).await;
    r.ctx.emit(Event::Plugin(HostEvent::AppStopped { appid: crate::types::AppId(570) }));
    eventually("back to base", || hw1.boost_state().mode == "firmware" && hw1.fan_state().mode == "auto").await;
    // AC: debounced, then the power rule.
    battery(&r.root(), 60, true);
    eventually("ac rule", || hw1.soc_state().balance == 5).await;
    // Battery below 20 % beats power; 2-point hysteresis on the way up.
    battery(&r.root(), 19, false);
    eventually("low rule", || hw1.boost_state().watts == 10).await;
    battery(&r.root(), 21, false);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(hw1.boost_state().watts, 10, "still below until 22");
    battery(&r.root(), 22, false);
    eventually("low rule left", || hw1.boost_state().mode == "firmware" && hw1.gpu_range_state().max_mhz == 1200).await;
    // Resume: rules again after the delay; an overridden knob is skipped until Take control.
    let _ = r.changes();
    hw1.override_knob("gpuRange");
    eventually("override seen", || r.changes().contains(&(Knob::GpuRange, ChangeReason::Overridden))).await;
    let gpu_writes = |h: &FakeHw1| h.writes().iter().filter(|w| w.starts_with("gpuRange=")).count();
    let before = gpu_writes(&hw1);
    r.som.clone().with_tdp(bathys_system::steamos_manager::TdpState { watts: 9, min: 3, max: 15 });
    let _ = r.plugin_events();
    r.sleep.send(SleepEvent::Suspending);
    r.sleep.send(SleepEvent::Resumed);
    let mut seen = Vec::new();
    eventually("suspend and resume events", || {
        seen.extend(r.plugin_events());
        seen.contains(&HostEvent::SessionSuspend) && seen.contains(&HostEvent::SessionResume)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(gpu_writes(&hw1), before, "the overridden knob was skipped");
    r.hw().take_control(Knob::GpuRange).await.unwrap();
    // Clear releases every knob the rules held.
    r.call(&a, "system.profiles.clear", json!({})).await.unwrap();
    assert_eq!(hw1.gpu_range_state().max_mhz, 2300);
    let p = r.call(&a, "system.profiles.get", json!({})).await.unwrap();
    assert_eq!(p, json!({"rules": [], "active": {"rule": null, "failed": []}}));
    r.stop().await;
}

#[tokio::test]
async fn rule_values_are_validated_and_permissions_checked_at_set_time() {
    let r = Rig::new(no_ppd()).await;
    let a = r.install("io.example.hw.rv", &["system.performance", "system.profiles"], json!({})).await;
    assert_eq!(
        code(
            r.call(&a, "system.profiles.set", json!({"rules": [{"id": "x", "when": {}, "set": {"fan": "max"}}]})).await
        ),
        ErrorCode::Eperm
    );
    assert_eq!(
        code(
            r.call(
                &a,
                "system.profiles.set",
                json!({"rules": [{"id": "x", "when": {}, "set": {"boost": {"mode": "manual", "watts": 99}}}]})
            )
            .await
        ),
        ErrorCode::Einval
    );
    assert!(r.call(&a, "system.profiles.get", json!({})).await.unwrap()["rules"].as_array().unwrap().is_empty());
    r.stop().await;
}

/// §11.8: `cpuLimits.minPerfPct` only in a rule whose `when.power` is `ac` (`EINVAL` at set
/// time, whatever the power source is now); such a rule is stored on battery and applies on AC.
#[tokio::test]
async fn min_perf_pct_rules_name_ac_and_apply_on_ac() {
    let r = Rig::new(no_ppd()).await;
    let hw1 = r.hw1.clone().unwrap();
    let a = r.install("io.example.hw.minperf", &["system.power.advanced", "system.profiles"], json!({})).await;
    let floor = hw1.cpu_limits_state().min_perf_pct;
    for when in [json!({}), json!({"power": "battery"}), json!({"batteryBelow": 20}), json!({"app": 570})] {
        let rules = json!({"rules": [
            {"id": "cap", "when": {"power": "ac"}, "set": {"cpuLimits": {"maxPerfPct": 90}}},
            {"id": "x", "when": when, "set": {"cpuLimits": {"minPerfPct": 30}}}
        ]});
        let e = r.call(&a, "system.profiles.set", rules).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "{}", e.message);
        assert!(e.message.contains("`x`") && e.message.contains("minPerfPct"), "{}", e.message);
    }
    assert!(r.call(&a, "system.profiles.get", json!({})).await.unwrap()["rules"].as_array().unwrap().is_empty());
    // On battery (the rig's default): stored, and it does not win.
    let ac_rule = json!({"rules": [{"id": "ac", "when": {"power": "ac"}, "set": {"cpuLimits": {"minPerfPct": 30}}}]});
    r.call(&a, "system.profiles.set", ac_rule).await.unwrap();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(hw1.cpu_limits_state().min_perf_pct, floor);
    // Plugged in: debounced, then the rule; unplugged: back to the default.
    hw1.set_ac(true);
    battery(&r.root(), 60, true);
    eventually("minPerfPct on AC", || hw1.cpu_limits_state().min_perf_pct == 30).await;
    let active = |p: Value| p["active"]["rule"].clone();
    assert_eq!(active(r.call(&a, "system.profiles.get", json!({})).await.unwrap()), json!("ac"));
    battery(&r.root(), 60, false);
    hw1.set_ac(false);
    let mut now = json!("ac");
    for _ in 0..200 {
        now = active(r.call(&a, "system.profiles.get", json!({})).await.unwrap());
        if now.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(now, json!(null), "no rule wins on battery");
    assert_eq!(hw1.cpu_limits_state().min_perf_pct, floor);
    r.stop().await;
}

// ---------------------------------------------------------------------------------------------
// Looks, info, sensors, events, health, consent
// ---------------------------------------------------------------------------------------------

#[tokio::test]
async fn looks_are_reserialised_suspended_under_host_ui_and_cleared_on_deactivation() {
    let r = Rig::new(Opts::default()).await;
    let looks = json!({"contributes": {"looks": [{"id": "warm", "title": "Warm", "lut": "assets/warm.cube"}]}});
    let a = r.install("io.example.hw.look", &["display.looks"], looks).await;
    assert_eq!(code(r.call(&a, "display.look.set", json!({"id": "cold"})).await), ErrorCode::Einval);
    r.call(&a, "display.look.set", json!({"id": "warm"})).await.unwrap();
    let cur = r.looks.current().unwrap();
    assert!(cur.g22.starts_with(r.ctx.paths().runtime_dir.join("looks")), "a re-serialised copy, not the package file");
    assert!(std::fs::read_to_string(&cur.g22).unwrap().starts_with("LUT_3D_SIZE 2\n"));
    r.ctx.emit(Event::HostUiShown { shown: true });
    eventually("suspended", || r.looks.current().is_none()).await;
    r.ctx.emit(Event::HostUiShown { shown: false });
    eventually("restored", || r.looks.current().is_some()).await;
    r.hw().plugin_deactivated(&a.id, DeactivateReason::Disabled).await;
    assert!(r.looks.current().is_none());
    r.stop().await;
}

#[tokio::test]
async fn info_sensors_battery_and_power_events() {
    let r = Rig::new(Opts::default()).await;
    put(&r.root(), "proc/sys/kernel/random/boot_id", "0a1b2c3d-0000-4000-8000-000000000001\n");
    let a = r.install("io.example.hw.info", &["system.info", "system.sensors"], json!({})).await;
    let info = r.call(&a, "system.info", json!({})).await.unwrap();
    assert_eq!(info["battery"], json!({"percent": 60, "charging": false, "ac": false}));
    assert_eq!(info["bootId"].as_str().unwrap().len(), 32);
    put(&r.root(), "sys/class/power_supply/BAT0/power_now", "8000000\n");
    let s = r.call(&a, "system.sensors.read", json!({})).await.unwrap();
    assert_eq!(s["battery"]["drawW"], 8.0);
    assert!(s.get("packageW").is_none());
    let _ = r.plugin_events();
    battery(&r.root(), 61, true);
    eventually("battery and power events", || {
        let ev = r.plugin_events();
        ev.contains(&HostEvent::BatteryChanged { percent: 61, charging: true, ac: true })
            || ev.contains(&HostEvent::PowerAc { online: true })
    })
    .await;
    r.stop().await;
}

#[tokio::test]
async fn health_state_and_consent_lines() {
    let r = Rig::new(Opts::default()).await;
    let h = r.hw().health().await;
    assert_eq!(h.knobs.len(), 16);
    for k in &h.knobs {
        assert!(bathys_proto::hardware::is_backend(&k.backend), "{k:?}");
    }
    assert!(h.provider.is_none());
    assert_eq!(h.ppd, bathys_proto::api::PpdPresence::Present);
    assert!(h.warnings.is_empty(), "{:?}", h.warnings);
    assert!(serde_json::to_value(&h).unwrap().get("warnings").is_none(), "absent when none");
    let st = r.hw().state().await.unwrap();
    assert_eq!(st.knobs.iter().find(|k| k.knob == Knob::Boost).unwrap().backend, "none");
    let env = r.hw().consent_envelope();
    let text = |p: Permission| env.get(&p).map(|l| l.iter().map(|l| l.text(str::to_owned)).collect::<Vec<_>>());
    assert!(
        text(Permission::SystemPerformance).unwrap().contains(&"Set the power limit: 3 to 15 W".to_owned()),
        "{env:?}"
    );
    assert_eq!(text(Permission::SystemPowerAdvanced), None, "no provider: `hw.none`");
    assert_eq!(text(Permission::SystemFan).unwrap(), ["Switch the fan between SteamOS and the device"]);
    assert_eq!(text(Permission::SystemProfiles).unwrap(), Vec::<String>::new(), "energy and fan rules are possible");
    r.stop().await;
}

/// `health.hardware.warnings` (§8.2): what the probes found, at most 8 of at most 300
/// characters, in the shape proto's decoder accepts; `layers.l0` is not degraded by them.
#[tokio::test]
async fn health_lists_the_probe_warnings() {
    let odd = FakeHw1::oxp3().with_identity(9, "Not A Slug", "x", &"d".repeat(400));
    let r = Rig::new(Opts { hw1: Some(odd), ppd: FakePowerProfiles::absent(), ..Opts::default() }).await;
    let h = r.hw().health().await;
    assert!((4..=bathys_proto::api::MAX_HARDWARE_WARNINGS).contains(&h.warnings.len()), "{:?}", h.warnings);
    assert!(h.warnings.iter().all(|w| w.starts_with("Hw1 provider: ")), "{:?}", h.warnings);
    assert!(h.warnings.iter().any(|w| w.contains("ApiVersion 9")), "{:?}", h.warnings);
    let long = h.warnings.iter().find(|w| w.contains("DeviceId")).unwrap();
    assert_eq!(long.chars().count(), bathys_proto::api::MAX_HARDWARE_WARNING_CHARS, "cut, not dropped");
    let back: bathys_proto::api::HardwareHealth = serde_json::from_value(serde_json::to_value(&h).unwrap()).unwrap();
    assert_eq!(back, h);
    assert_eq!(r.ctx.layer_health().l0.state, bathys_proto::layers::LayerState::Ok);
    r.stop().await;
}

#[tokio::test]
async fn broker_routes_and_authorizes_hardware_methods() {
    let r = Rig::new(Opts::default()).await;
    let a = r.install("io.example.hw.broker", &["system.info"], json!({})).await;
    let call = CallCtx { plugin: a.clone(), run: RunId(1), call_id: 1 };
    let b = r.ctx.svc().broker.clone();
    assert_eq!(b.call(&call, "system.tdp.get", &json!({})).await.unwrap_err().code, ErrorCode::Eperm, "not granted");
    b.call(&call, "system.hardware.get", &json!({})).await.unwrap();
    b.call(&call, "system.hardware.release", &json!({"knobs": ["fan"]})).await.unwrap();
    assert_eq!(
        b.call(&call, "system.hardware.release", &json!({"knobs": ["tdp"]})).await.unwrap_err().code,
        ErrorCode::Einval
    );
    r.stop().await;
}

/// Attack: a second plugin with the same permissions tries to steal, release or rule a knob
/// another plugin leases, and both send values a lenient decoder would coerce (strings,
/// floats, huge numbers, booleans, arrays, other modes' fields). Nothing reaches the provider
/// and the lease stays where it was.
#[tokio::test]
async fn lease_theft_and_hostile_values_are_refused() {
    let r = Rig::new(no_ppd()).await;
    let hw1 = r.hw1.clone().unwrap();
    let a = r.install("io.example.hw.owner", &["system.performance", "system.power.advanced"], json!({})).await;
    let b = r
        .install("io.example.hw.thief", &["system.performance", "system.power.advanced", "system.profiles"], json!({}))
        .await;
    r.sup.open(&a.id, false);
    r.sup.open(&b.id, false);
    r.call(&a, "system.boost.set", json!({"mode": "manual", "watts": 30})).await.unwrap();
    let before = hw1.writes().len();
    async fn boost_lease(r: &Rig, p: &Arc<PluginCtx>) -> Value {
        let v = r.call(p, "system.hardware.get", json!({})).await.unwrap();
        v["knobs"].as_array().unwrap().iter().find(|k| k["knob"] == "boost").unwrap()["lease"].clone()
    }
    assert_eq!(boost_lease(&r, &b).await, json!("Plugin owner"));
    // Steal by setting, by releasing it as if it were its own, and through a rule.
    assert_eq!(code(r.call(&b, "system.boost.set", json!({"mode": "manual", "watts": 20})).await), ErrorCode::Ebusy);
    r.call(&b, "system.hardware.release", json!({"knobs": ["boost"]})).await.unwrap();
    r.call(&b, "system.hardware.release", json!({})).await.unwrap();
    let rule = json!({"rules": [{"id": "x", "when": {}, "set": {"boost": {"mode": "manual", "watts": 20}}}]});
    assert_eq!(code(r.call(&b, "system.profiles.set", rule).await), ErrorCode::Ebusy);
    assert_eq!(hw1.boost_state().mode, "manual");
    assert_eq!(hw1.boost_state().watts, 30, "the owner's value stays");
    assert_eq!(boost_lease(&r, &b).await, json!("Plugin owner"), "the lease did not move");
    // Values that are not exactly the shape and range of the knob.
    for p in [
        json!({"mode": "manual", "watts": 1e30}),
        json!({"mode": "manual", "watts": 4294967326u64}),
        json!({"mode": "manual", "watts": -1}),
        json!({"mode": "manual", "watts": "30"}),
        json!({"mode": "manual", "watts": true}),
        json!({"mode": "manual", "watts": null}),
        json!({"mode": "manual", "watts": [30]}),
        json!({"mode": "manual", "watts": {"v": 30}}),
        json!({"mode": "manual", "watts": 30.000001}),
        json!({"mode": "MANUAL", "watts": 30}),
        json!({"mode": "manual", "watts": 30, "pl4": 120}),
        json!({"mode": "manual"}),
        json!({"mode": "follow", "watts": 30}),
        json!({"mode": "follow", "offsetW": 1000}),
        json!({"mode": "undervolt"}),
        json!([{"mode": "manual", "watts": 30}]),
    ] {
        let c = code(r.call(&a, "system.boost.set", p.clone()).await);
        assert_eq!(c, ErrorCode::Einval, "{p}");
    }
    assert_eq!(code(r.call(&b, "system.hardware.release", json!({"knobs": ["tdp"]})).await), ErrorCode::Einval);
    assert_eq!(
        code(r.call(&b, "system.hardware.release", json!({"knobs": ["boost", "boost "]})).await),
        ErrorCode::Einval
    );
    assert_eq!(hw1.writes().len(), before, "nothing reached the provider");
    r.stop().await;
}

#[tokio::test]
async fn bluetooth_lists_paired_devices_turns_on_and_off_and_connects() {
    let bt = FakeBluetooth::new();
    let r = Rig::new(Opts { bluetooth: bt.clone(), ..Opts::default() }).await;
    let p = r.install("io.example.hw.bt", &["system.bluetooth"], json!({"api": "^1.2"})).await;
    let s = r.call(&p, "system.bluetooth.get", json!({})).await.unwrap();
    assert_eq!((s["available"].clone(), s["powered"].clone()), (json!(true), json!(true)));
    assert_eq!(
        s["devices"][0],
        json!({"address": "A0:AB:51:00:00:01", "name": "Wireless Controller", "icon": "input-gaming", "connected": false, "battery": 80})
    );
    assert!(s["devices"][1].get("battery").is_none(), "no battery: no key");
    let closed = r.call(&p, "system.bluetooth.set", json!({"powered": false})).await;
    assert_eq!(code(closed), ErrorCode::Eperm, "writes need an open surface");
    assert!(bt.lock().powered);
    r.sup.open(&p.id, true);
    r.call(&p, "system.bluetooth.connect", json!({"address": "a0:ab:51:00:00:01", "connected": true})).await.unwrap();
    assert!(bt.lock().devices[0].connected);
    let bad = r.call(&p, "system.bluetooth.connect", json!({"address": "a0:ab:51:00:00", "connected": true})).await;
    assert_eq!(code(bad), ErrorCode::Einval);
    let unknown =
        r.call(&p, "system.bluetooth.connect", json!({"address": "00:00:00:00:00:00", "connected": true})).await;
    assert_eq!(code(unknown), ErrorCode::Einval);
    r.call(&p, "system.bluetooth.set", json!({"powered": false})).await.unwrap();
    assert!(!bt.lock().powered && !bt.lock().devices[0].connected);
    let off = r.call(&p, "system.bluetooth.connect", json!({"address": "10:94:97:00:00:02", "connected": true})).await;
    assert_eq!(code(off), ErrorCode::Ebusy);
}

#[tokio::test]
async fn bluetooth_reads_but_never_writes_in_safe_mode() {
    let bt = FakeBluetooth::new();
    let r = Rig::new(Opts { bluetooth: bt.clone(), safe: true, ..Opts::default() }).await;
    let p = r.install("io.example.hw.bt", &["system.bluetooth"], json!({"api": "^1.2"})).await;
    r.sup.open(&p.id, true);
    r.call(&p, "system.bluetooth.get", json!({})).await.unwrap();
    assert_eq!(code(r.call(&p, "system.bluetooth.set", json!({"powered": false})).await), ErrorCode::Eperm);
    let c = r.call(&p, "system.bluetooth.connect", json!({"address": "A0:AB:51:00:00:01", "connected": true})).await;
    assert_eq!(code(c), ErrorCode::Eperm);
    assert!(bt.lock().powered && !bt.lock().devices[0].connected);
}
