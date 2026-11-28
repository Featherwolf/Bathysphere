// SPDX-License-Identifier: GPL-2.0-or-later
//! Private-bus fakes for M5's D-Bus tests: a steamos-manager user daemon on a private session
//! bus (the property names, types and object layout of `com.steampowered.SteamOSManager1`, with
//! `TdpLimit1` relayed), and bathys-system's power-profiles-daemon, logind and Hw1 fakes on a
//! private system bus.

#![allow(dead_code)]

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use bathys_system::bus_fakes;
use bathys_system::hw1::FakeHw1;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::Value;
use zbus::{fdo, Connection};

use crate::harness::PrivateBus;

const PATH: &str = "/com/steampowered/SteamOSManager1";
const NAME: &str = "com.steampowered.SteamOSManager1";

/// What the steamos-manager fake holds.
#[derive(Debug, Clone)]
pub struct SomState {
    pub tdp: u32,
    pub level: String,
    pub clock: u32,
    pub governor: String,
    pub fan: u32,
    pub charge: i32,
    /// Writes to `TdpLimit` are accepted but never take (another writer, a failing remote).
    pub drop_tdp: bool,
    /// Accepted property writes, `Name=value`.
    pub log: Vec<String>,
}

type Shared = Arc<Mutex<SomState>>;

fn lock(s: &Shared) -> MutexGuard<'_, SomState> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

struct Tdp(Shared);

#[zbus::interface(name = "com.steampowered.SteamOSManager1.TdpLimit1")]
impl Tdp {
    #[zbus(property)]
    async fn tdp_limit(&self) -> u32 {
        lock(&self.0).tdp
    }
    #[zbus(property)]
    async fn set_tdp_limit(&mut self, limit: u32) -> fdo::Result<()> {
        let mut s = lock(&self.0);
        if !(5..=35).contains(&limit) {
            return Err(fdo::Error::InvalidArgs(format!("{limit} W outside [5, 35]")));
        }
        s.log.push(format!("TdpLimit={limit}"));
        if !s.drop_tdp {
            s.tdp = limit;
        }
        Ok(())
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn tdp_limit_min(&self) -> u32 {
        5
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn tdp_limit_max(&self) -> u32 {
        35
    }
}

struct Gpu(Shared);

#[zbus::interface(name = "com.steampowered.SteamOSManager1.GpuPerformanceLevel1")]
impl Gpu {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_gpu_performance_levels(&self) -> Vec<String> {
        vec!["auto".into(), "low".into(), "high".into(), "manual".into()]
    }
    #[zbus(property)]
    async fn gpu_performance_level(&self) -> String {
        lock(&self.0).level.clone()
    }
    #[zbus(property)]
    async fn set_gpu_performance_level(&mut self, level: String) -> fdo::Result<()> {
        let mut s = lock(&self.0);
        s.log.push(format!("GpuPerformanceLevel={level}"));
        s.level = level;
        Ok(())
    }
    #[zbus(property)]
    async fn manual_gpu_clock(&self) -> u32 {
        lock(&self.0).clock
    }
    #[zbus(property)]
    async fn set_manual_gpu_clock(&mut self, clock: u32) -> fdo::Result<()> {
        let mut s = lock(&self.0);
        s.log.push(format!("ManualGpuClock={clock}"));
        s.clock = clock;
        Ok(())
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn manual_gpu_clock_min(&self) -> u32 {
        100
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn manual_gpu_clock_max(&self) -> u32 {
        2300
    }
}

struct Scaling(Shared);

#[zbus::interface(name = "com.steampowered.SteamOSManager1.CpuScaling1")]
impl Scaling {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_cpu_scaling_governors(&self) -> Vec<String> {
        ["performance", "powersave", "schedutil"].map(String::from).to_vec()
    }
    #[zbus(property)]
    async fn cpu_scaling_governor(&self) -> String {
        lock(&self.0).governor.clone()
    }
    #[zbus(property)]
    async fn set_cpu_scaling_governor(&mut self, g: String) -> fdo::Result<()> {
        let mut s = lock(&self.0);
        s.log.push(format!("CpuScalingGovernor={g}"));
        s.governor = g;
        Ok(())
    }
}

struct Fan(Shared);

#[zbus::interface(name = "com.steampowered.SteamOSManager1.FanControl1")]
impl Fan {
    #[zbus(property)]
    async fn fan_control_state(&self) -> u32 {
        lock(&self.0).fan
    }
    #[zbus(property)]
    async fn set_fan_control_state(&mut self, state: u32) -> fdo::Result<()> {
        if state > 1 {
            return Err(fdo::Error::InvalidArgs(format!("FanControlState {state}")));
        }
        let mut s = lock(&self.0);
        s.log.push(format!("FanControlState={state}"));
        s.fan = state;
        Ok(())
    }
}

struct Charge(Shared);

#[zbus::interface(name = "com.steampowered.SteamOSManager1.BatteryChargeLimit1")]
impl Charge {
    #[zbus(property)]
    async fn max_charge_level(&self) -> i32 {
        lock(&self.0).charge
    }
    #[zbus(property)]
    async fn set_max_charge_level(&mut self, level: i32) -> fdo::Result<()> {
        let mut s = lock(&self.0);
        s.log.push(format!("MaxChargeLevel={level}"));
        s.charge = level;
        Ok(())
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn suggested_minimum_limit(&self) -> i32 {
        10
    }
}

struct Manager2;

#[zbus::interface(name = "com.steampowered.SteamOSManager1.Manager2")]
impl Manager2 {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn device_model(&self) -> (String, String) {
        ("onexplayer_3".into(), String::new())
    }
}

struct Remote(Vec<String>);

#[zbus::interface(name = "com.steampowered.SteamOSManager1.RemoteInterface1")]
impl Remote {
    #[zbus(property)]
    async fn remote_interfaces(&self) -> Vec<String> {
        self.0.clone()
    }
}

/// A running steamos-manager fake.
pub struct Som {
    conn: Connection,
    state: Shared,
}

impl Som {
    /// Serve on `conn`'s bus; `TdpLimit1` is listed as relayed.
    pub async fn serve(conn: &Connection) -> Som {
        let state: Shared = Arc::new(Mutex::new(SomState {
            tdp: 25,
            level: "auto".into(),
            clock: 1200,
            governor: "schedutil".into(),
            fan: 1,
            charge: 100,
            drop_tdp: false,
            log: Vec::new(),
        }));
        let s = conn.object_server();
        s.at(PATH, Tdp(state.clone())).await.unwrap();
        s.at(PATH, Gpu(state.clone())).await.unwrap();
        s.at(PATH, Scaling(state.clone())).await.unwrap();
        s.at(PATH, Fan(state.clone())).await.unwrap();
        s.at(PATH, Charge(state.clone())).await.unwrap();
        s.at(PATH, Manager2).await.unwrap();
        s.at(PATH, Remote(vec!["com.steampowered.SteamOSManager1.TdpLimit1".into()])).await.unwrap();
        conn.request_name(NAME).await.unwrap();
        Som { conn: conn.clone(), state }
    }

    /// The state.
    pub fn lock(&self) -> MutexGuard<'_, SomState> {
        lock(&self.state)
    }

    /// Emit `PropertiesChanged` for one property (another writer changed it).
    pub async fn notify(&self, iface: &'static str, prop: &'static str, v: Value<'_>) {
        let emitter = SignalEmitter::new(&self.conn, PATH).unwrap();
        let name = zbus::names::InterfaceName::from_static_str(iface).unwrap();
        let mut changed = HashMap::new();
        changed.insert(prop, v);
        fdo::Properties::properties_changed(&emitter, name, changed, Cow::Borrowed(&[])).await.unwrap();
    }

    /// Steam sets the TDP (as Steam's slider does), with the change signal.
    pub async fn steam_sets_tdp(&self, watts: u32) {
        self.lock().tdp = watts;
        self.notify("com.steampowered.SteamOSManager1.TdpLimit1", "TdpLimit", Value::from(watts)).await;
    }

    /// Another program sets the governor, with the change signal.
    pub async fn other_sets_governor(&self, g: &str) {
        self.lock().governor = g.into();
        self.notify("com.steampowered.SteamOSManager1.CpuScaling1", "CpuScalingGovernor", Value::from(g.to_owned()))
            .await;
    }
}

/// Both buses and every fake.
pub struct Buses {
    pub session: PrivateBus,
    pub system: PrivateBus,
    pub som: Som,
    pub hw1: FakeHw1,
    pub hw1_conn: Connection,
    pub ppd: bus_fakes::ppd::FakePpd,
    pub ppd_conn: Option<Connection>,
    pub logind: bus_fakes::logind::FakeLogind,
    _conns: Vec<Connection>,
}

async fn conn(bus: &PrivateBus) -> Connection {
    zbus::connection::Builder::address(bus.address.as_str()).unwrap().build().await.unwrap()
}

impl Buses {
    /// Start both buses and the fakes, or `None` without `dbus-daemon`.
    pub async fn start(uid: u32) -> Option<Buses> {
        let session = PrivateBus::start()?;
        let system = PrivateBus::start()?;
        let som_conn = conn(&session).await;
        let som = Som::serve(&som_conn).await;
        let hw1 = FakeHw1::oxp3();
        let hw1_conn = conn(&system).await;
        bus_fakes::hw1::serve(&hw1_conn, hw1.clone()).await.unwrap();
        let ppd_conn = conn(&system).await;
        let ppd = bus_fakes::ppd::serve(&ppd_conn, "power-profiles-daemon").await.unwrap();
        let logind_conn = conn(&system).await;
        let logind = bus_fakes::logind::serve(&logind_conn, uid).await.unwrap();
        Some(Buses {
            session,
            system,
            som,
            hw1,
            hw1_conn,
            ppd,
            ppd_conn: Some(ppd_conn),
            logind,
            _conns: vec![som_conn, logind_conn],
        })
    }

    /// The provider emits `Changed(knob, reason)` for every change the in-memory fake noted
    /// outside a D-Bus call (a safety revert, an override, a power-source change).
    pub async fn provider_flush(&self) {
        for c in self.hw1.take_changes() {
            self.hw1_conn
                .emit_signal(
                    None::<()>,
                    bathys_system::hw1::PATH,
                    bathys_system::hw1::iface::PROVIDER1,
                    "Changed",
                    &(c.knob.as_str(), c.reason.as_str()),
                )
                .await
                .unwrap();
        }
    }

    /// power-profiles-daemon exits (its name loses its owner).
    pub async fn stop_ppd(&mut self) {
        if let Some(c) = self.ppd_conn.take() {
            c.release_name(bathys_system::power_profiles::BUS_NAME).await.unwrap();
            drop(c);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// A battery at `percent` and a mains adapter under `<root>/sys/class/power_supply`.
pub fn battery(root: &std::path::Path, percent: u8, ac: bool) {
    let put = |rel: &str, text: &str| {
        let f = root.join(rel);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    };
    put("sys/class/power_supply/BAT0/type", "Battery\n");
    put("sys/class/power_supply/BAT0/capacity", &format!("{percent}\n"));
    put("sys/class/power_supply/BAT0/status", if ac { "Charging\n" } else { "Discharging\n" });
    put("sys/class/power_supply/ADP0/type", "Mains\n");
    put("sys/class/power_supply/ADP0/online", if ac { "1\n" } else { "0\n" });
}
