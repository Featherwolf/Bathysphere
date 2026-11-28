// SPDX-License-Identifier: GPL-2.0-or-later
//! End-to-end tests of the real SteamOS Manager client against a fake service implemented
//! with zbus on a private `dbus-daemon`. The fake mirrors the property names, types and
//! object layout of steamos-manager's user daemon (`com.steampowered.SteamOSManager1` at
//! `/com/steampowered/SteamOSManager1`).

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bathys_system::steamos_manager::{
    Backend, ChargeLimitState, DeviceModel, HardwareControl, HwInterface, SteamOsManager, BUS_NAME,
    MANAGER_PATH, POWERSTATION_BUS_NAME,
};
use common::PrivateBus;
use zbus::fdo;

type Log = Arc<Mutex<Vec<String>>>;

fn log(l: &Log, s: impl Into<String>) {
    l.lock().unwrap().push(s.into());
}

struct Tdp {
    limit: u32,
    min: u32,
    max: u32,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.TdpLimit1")]
impl Tdp {
    #[zbus(property)]
    async fn tdp_limit(&self) -> u32 {
        self.limit
    }
    #[zbus(property)]
    async fn set_tdp_limit(&mut self, limit: u32) -> fdo::Result<()> {
        log(&self.log, format!("TdpLimit={limit}"));
        if !(self.min..=self.max).contains(&limit) {
            return Err(fdo::Error::Failed("Invalid limit".into()));
        }
        self.limit = limit;
        Ok(())
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn tdp_limit_min(&self) -> u32 {
        self.min
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn tdp_limit_max(&self) -> u32 {
        self.max
    }
}

struct Gpu {
    level: String,
    clock: u32,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.GpuPerformanceLevel1")]
impl Gpu {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_gpu_performance_levels(&self) -> Vec<String> {
        ["auto", "low", "high", "manual", "profile_peak"]
            .map(String::from)
            .to_vec()
    }
    #[zbus(property)]
    async fn gpu_performance_level(&self) -> String {
        self.level.clone()
    }
    #[zbus(property)]
    async fn set_gpu_performance_level(&mut self, level: String) -> fdo::Result<()> {
        log(&self.log, format!("GpuPerformanceLevel={level}"));
        self.level = level;
        Ok(())
    }
    #[zbus(property)]
    async fn manual_gpu_clock(&self) -> u32 {
        self.clock
    }
    #[zbus(property)]
    async fn set_manual_gpu_clock(&mut self, clock: u32) -> fdo::Result<()> {
        log(&self.log, format!("ManualGpuClock={clock}"));
        if self.level != "manual" {
            return Err(fdo::Error::Failed("not manual".into()));
        }
        self.clock = clock;
        Ok(())
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn manual_gpu_clock_min(&self) -> u32 {
        200
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn manual_gpu_clock_max(&self) -> u32 {
        1600
    }
}

struct Profile {
    profile: String,
    in_game: bool,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.PerformanceProfile1")]
impl Profile {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_performance_profiles(&self) -> Vec<String> {
        vec!["low-power".into(), "balanced".into(), "performance".into()]
    }
    #[zbus(property)]
    async fn performance_profile(&self) -> String {
        self.profile.clone()
    }
    #[zbus(property)]
    async fn set_performance_profile(&mut self, profile: String) -> fdo::Result<()> {
        if self.in_game {
            // What steamos-manager's validate_header answers to senders in /app-steam-app.
            return Err(fdo::Error::AuthFailed(
                "Cannot message SteamOS Manager from within a game".into(),
            ));
        }
        log(&self.log, format!("PerformanceProfile={profile}"));
        self.profile = profile;
        Ok(())
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn suggested_default_performance_profile(&self) -> String {
        "balanced".into()
    }
}

/// steamos-manager's local `BatteryChargeLimit1`: the root daemon writes -1 as 0
/// (`root.rs`), the user daemon reports a level <= 0 as -1 (`user.rs`).
struct Charge {
    /// The sysfs value.
    raw: i32,
    min: i32,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.BatteryChargeLimit1")]
impl Charge {
    #[zbus(property)]
    async fn max_charge_level(&self) -> i32 {
        if self.raw <= 0 {
            -1
        } else {
            self.raw
        }
    }
    #[zbus(property)]
    async fn set_max_charge_level(&mut self, level: i32) -> fdo::Result<()> {
        log(&self.log, format!("MaxChargeLevel={level}"));
        let raw = if level == -1 { 0 } else { level };
        if !(0..=100).contains(&raw) {
            return Err(fdo::Error::Failed("Invalid limit".into()));
        }
        self.raw = raw;
        Ok(())
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn suggested_minimum_limit(&self) -> i32 {
        self.min
    }
}

struct GpuPower {
    profile: String,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.GpuPowerProfile1")]
impl GpuPower {
    #[zbus(property)]
    async fn available_gpu_power_profiles(&self) -> Vec<String> {
        vec!["3d_full_screen".into(), "video".into(), "capped".into()]
    }
    #[zbus(property)]
    async fn gpu_power_profile(&self) -> String {
        self.profile.clone()
    }
    #[zbus(property)]
    async fn set_gpu_power_profile(&mut self, profile: String) -> fdo::Result<()> {
        log(&self.log, format!("GpuPowerProfile={profile}"));
        self.profile = profile;
        Ok(())
    }
}

struct Boost {
    state: u32,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.CpuBoost1")]
impl Boost {
    #[zbus(property)]
    async fn cpu_boost_state(&self) -> u32 {
        self.state
    }
    #[zbus(property)]
    async fn set_cpu_boost_state(&mut self, state: u32) -> fdo::Result<()> {
        log(&self.log, format!("CpuBoostState={state}"));
        self.state = state;
        Ok(())
    }
}

struct Scaling {
    governor: String,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.CpuScaling1")]
impl Scaling {
    #[zbus(property)]
    async fn available_cpu_scaling_governors(&self) -> Vec<String> {
        vec!["performance".into(), "powersave".into()]
    }
    #[zbus(property)]
    async fn cpu_scaling_governor(&self) -> String {
        self.governor.clone()
    }
    #[zbus(property)]
    async fn set_cpu_scaling_governor(&mut self, governor: String) -> fdo::Result<()> {
        log(&self.log, format!("CpuScalingGovernor={governor}"));
        self.governor = governor;
        Ok(())
    }
}

struct Fan {
    state: u32,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.FanControl1")]
impl Fan {
    #[zbus(property)]
    async fn fan_control_state(&self) -> u32 {
        self.state
    }
    #[zbus(property)]
    async fn set_fan_control_state(&mut self, state: u32) -> fdo::Result<()> {
        log(&self.log, format!("FanControlState={state}"));
        self.state = state;
        Ok(())
    }
}

struct Manager2 {
    model: (String, String),
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.Manager2")]
impl Manager2 {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn device_model(&self) -> (String, String) {
        self.model.clone()
    }
}

/// A `TdpLimit1` whose setter returns before it applies, like steamos-manager's; with
/// `apply_after: None` the write never takes (another writer, a failing remote).
struct LazyTdp {
    limit: Arc<Mutex<u32>>,
    apply_after: Option<Duration>,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.TdpLimit1")]
impl LazyTdp {
    #[zbus(property)]
    async fn tdp_limit(&self) -> u32 {
        *self.limit.lock().unwrap()
    }
    #[zbus(property)]
    async fn set_tdp_limit(&mut self, limit: u32) -> fdo::Result<()> {
        log(&self.log, format!("TdpLimit={limit}"));
        if let Some(after) = self.apply_after {
            let cell = self.limit.clone();
            tokio::spawn(async move {
                tokio::time::sleep(after).await;
                *cell.lock().unwrap() = limit;
            });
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

struct Remote {
    relayed: Vec<String>,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.RemoteInterface1")]
impl Remote {
    #[zbus(property)]
    async fn remote_interfaces(&self) -> Vec<String> {
        self.relayed.clone()
    }
}

/// Answers TdpLimit only after a long sleep.
struct SlowTdp;

#[zbus::interface(name = "com.steampowered.SteamOSManager1.TdpLimit1")]
impl SlowTdp {
    #[zbus(property)]
    async fn tdp_limit(&self) -> u32 {
        tokio::time::sleep(Duration::from_secs(3)).await;
        10
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn tdp_limit_min(&self) -> u32 {
        tokio::time::sleep(Duration::from_secs(3)).await;
        3
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn tdp_limit_max(&self) -> u32 {
        15
    }
}

async fn full_service(bus: &PrivateBus, log: &Log, in_game: bool) -> zbus::Connection {
    zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(BUS_NAME)
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Tdp {
                limit: 15,
                min: 3,
                max: 15,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Gpu {
                level: "auto".into(),
                clock: 1600,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Profile {
                profile: "balanced".into(),
                in_game,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Charge {
                raw: 0,
                min: 20,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            GpuPower {
                profile: "3d_full_screen".into(),
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Boost {
                state: 1,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Scaling {
                governor: "powersave".into(),
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Fan {
                state: 1,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Remote {
                relayed: vec![HwInterface::BatteryChargeLimit1.dbus_name().to_string()],
            },
        )
        .unwrap()
        .build()
        .await
        .unwrap()
}

#[tokio::test]
async fn full_device_get_set_and_bounds() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let _service = full_service(&bus, &log, false).await;
    // A stand-in for PowerStation on the "system" bus (here: the same private bus).
    let _powerstation = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(POWERSTATION_BUS_NAME)
        .unwrap()
        .build()
        .await
        .unwrap();

    let hw = SteamOsManager::with_connection(bus.connect().await)
        .with_system_connection(bus.connect().await);

    // Probe: everything present, charge limit relayed, PowerStation seen.
    let probe = hw.probe().await.unwrap();
    assert!(probe.service_present);
    assert_eq!(probe.tdp, Some(Backend::SteamOsManager));
    assert_eq!(probe.gpu, Some(Backend::SteamOsManager));
    assert_eq!(probe.gpu_power_profile, Some(Backend::SteamOsManager));
    assert_eq!(probe.profile, Some(Backend::SteamOsManager));
    assert_eq!(probe.cpu_boost, Some(Backend::SteamOsManager));
    assert_eq!(probe.governor, Some(Backend::SteamOsManager));
    assert_eq!(probe.fan, Some(Backend::SteamOsManager));
    assert_eq!(probe.charge_limit, Some(Backend::SteamOsManagerRemote));
    assert_eq!(
        probe.relayed_interfaces,
        vec![HwInterface::BatteryChargeLimit1.dbus_name().to_string()]
    );
    assert_eq!(probe.powerstation_on_system_bus, Some(true));
    // No Manager2: not a Steam Deck.
    assert_eq!(probe.device_model, None);
    assert_eq!(hw.device_model().await.unwrap(), None);
    // Nobody we know serves the relayed interface (no remotes.d file, no Hw1 name).
    assert_eq!(probe.remotes.len(), 1);
    assert_eq!(probe.remotes[0].bus_name, None);
    assert_eq!(
        probe
            .backend_id(HwInterface::BatteryChargeLimit1)
            .as_deref(),
        Some("steamos-manager-remote")
    );

    // TDP.
    let tdp = hw.tdp().await.unwrap();
    assert_eq!((tdp.watts, tdp.min, tdp.max), (15, 3, 15));
    hw.set_tdp(7).await.unwrap();
    assert_eq!(hw.tdp().await.unwrap().watts, 7);
    assert_eq!(hw.set_tdp(2).await.unwrap_err().code(), "EINVAL");
    assert_eq!(hw.set_tdp(16).await.unwrap_err().code(), "EINVAL");

    // GPU: level then clock; clock outside range or without manual is refused locally.
    let gpu = hw.gpu().await.unwrap();
    assert_eq!(gpu.level, "auto");
    assert_eq!((gpu.min, gpu.max), (Some(200), Some(1600)));
    assert_eq!(
        hw.set_gpu("auto", Some(800)).await.unwrap_err().code(),
        "EINVAL"
    );
    assert_eq!(
        hw.set_gpu("manual", Some(1601)).await.unwrap_err().code(),
        "EINVAL"
    );
    assert_eq!(
        hw.set_gpu("turbo", None).await.unwrap_err().code(),
        "EINVAL"
    );
    hw.set_gpu("manual", Some(800)).await.unwrap();
    let gpu = hw.gpu().await.unwrap();
    assert_eq!((gpu.level.as_str(), gpu.clock_mhz), ("manual", Some(800)));
    // Same level again: only the clock is written.
    hw.set_gpu("manual", Some(900)).await.unwrap();

    // Profile.
    let p = hw.profile().await.unwrap();
    assert_eq!(p.profile, "balanced");
    assert_eq!(p.available.len(), 3);
    assert_eq!(hw.set_profile("turbo").await.unwrap_err().code(), "EINVAL");
    hw.set_profile("performance").await.unwrap();
    assert_eq!(hw.profile().await.unwrap().profile, "performance");

    // Charge limit off the Deck: the user daemon reports the level 0 as -1, which is
    // unknown here (0 would block charging; it is never assumed to mean "no limit").
    assert_eq!(hw.charge_limit().await.unwrap_err().code(), "ENOTSUP");
    assert_eq!(hw.set_charge_limit(19).await.unwrap_err().code(), "EINVAL");
    assert_eq!(hw.set_charge_limit(101).await.unwrap_err().code(), "EINVAL");
    hw.set_charge_limit(80).await.unwrap();
    assert_eq!(
        hw.charge_limit().await.unwrap(),
        ChargeLimitState {
            percent: 80,
            min: 20,
            max: 100
        }
    );
    // "No limit" is 100, never -1, off the Deck.
    hw.set_charge_limit(100).await.unwrap();
    assert_eq!(hw.charge_limit().await.unwrap().percent, 100);

    // GPU power profile, CPU boost, governor, fan.
    let gp = hw.gpu_power_profile().await.unwrap();
    assert_eq!(gp.profile, "3d_full_screen");
    assert_eq!(
        hw.set_gpu_power_profile("turbo").await.unwrap_err().code(),
        "EINVAL"
    );
    hw.set_gpu_power_profile("video").await.unwrap();
    assert_eq!(hw.gpu_power_profile().await.unwrap().profile, "video");
    assert!(hw.cpu_boost().await.unwrap().enabled);
    hw.set_cpu_boost(false).await.unwrap();
    assert!(!hw.cpu_boost().await.unwrap().enabled);
    let g = hw.governor().await.unwrap();
    assert_eq!(g.governor, "powersave");
    assert_eq!(
        hw.set_governor("ondemand").await.unwrap_err().code(),
        "EINVAL"
    );
    hw.set_governor("performance").await.unwrap();
    assert_eq!(hw.governor().await.unwrap().governor, "performance");
    let f = hw.fan().await.unwrap();
    assert_eq!((f.mode.as_str(), f.modes.len()), ("os", 2));
    assert_eq!(hw.set_fan("max").await.unwrap_err().code(), "EINVAL");
    hw.set_fan("firmware").await.unwrap();
    assert_eq!(hw.fan().await.unwrap().mode, "firmware");

    // Only in-range writes ever reached the service, in the right order.
    assert_eq!(
        *log.lock().unwrap(),
        vec![
            "TdpLimit=7",
            "GpuPerformanceLevel=manual",
            "ManualGpuClock=800",
            "ManualGpuClock=900",
            "PerformanceProfile=performance",
            "MaxChargeLevel=80",
            "MaxChargeLevel=100",
            "GpuPowerProfile=video",
            "CpuBoostState=0",
            "CpuScalingGovernor=performance",
            "FanControlState=0",
        ]
    );
}

/// On a Steam Deck (`Manager2.DeviceModel` = `steam_deck`), "no limit" is sent as -1 and a
/// level reported as -1 (the hwmon 0) reads as 100.
#[tokio::test]
async fn steam_deck_charge_limit_uses_minus_one() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let _service = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(BUS_NAME)
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Charge {
                raw: 0,
                min: 10,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Manager2 {
                model: ("steam_deck".into(), "Galileo".into()),
            },
        )
        .unwrap()
        .build()
        .await
        .unwrap();
    let hw = SteamOsManager::with_connection(bus.connect().await);
    assert_eq!(
        hw.device_model().await.unwrap(),
        Some(DeviceModel {
            device: "steam_deck".into(),
            variant: "Galileo".into()
        })
    );
    assert!(hw.probe().await.unwrap().is_steam_deck());
    assert_eq!(
        hw.charge_limit().await.unwrap(),
        ChargeLimitState {
            percent: 100,
            min: 10,
            max: 100
        }
    );
    hw.set_charge_limit(80).await.unwrap();
    assert_eq!(hw.charge_limit().await.unwrap().percent, 80);
    hw.set_charge_limit(100).await.unwrap();
    assert_eq!(hw.charge_limit().await.unwrap().percent, 100);
    assert_eq!(hw.set_charge_limit(9).await.unwrap_err().code(), "EINVAL");
    assert_eq!(
        *log.lock().unwrap(),
        vec!["MaxChargeLevel=80", "MaxChargeLevel=-1"]
    );
}

/// Relayed interfaces name their remote: from `remotes.d`, else the Hw1 provider's name
/// when it has an owner; `NameHasOwner` is asked on the system bus.
#[tokio::test]
async fn relayed_remotes_are_reported_with_their_bus_names() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let dir = tempfile::tempdir().unwrap();
    let usr = dir.path().join("usr");
    std::fs::create_dir_all(&usr).unwrap();
    std::fs::write(
        usr.join("50-oxp3-hw.toml"),
        "[TdpLimit1]\nbus_name = \"io.github.featherwolf.Bathysphere.Hw1.TdpLimit1\"\nobject_path = \"/io/github/featherwolf/Bathysphere/Hw1/SteamOSManager\"\n\
         [FanControl1]\nbus_name = \"local.other.Fan\"\nobject_path = \"/x\"\n",
    )
    .unwrap();
    let relayed = [
        HwInterface::TdpLimit1,
        HwInterface::BatteryChargeLimit1,
        HwInterface::FanControl1,
    ]
    .map(|i| i.dbus_name().to_string())
    .to_vec();
    let _service = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(BUS_NAME)
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Tdp {
                limit: 15,
                min: 5,
                max: 35,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Charge {
                raw: 80,
                min: 50,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Fan {
                state: 1,
                log: log.clone(),
            },
        )
        .unwrap()
        .serve_at(MANAGER_PATH, Remote { relayed })
        .unwrap()
        .build()
        .await
        .unwrap();
    // The provider's remote names on the "system" bus (the same private bus here); the
    // charge remote has no remotes.d entry in this test, the fan remote's name has no owner.
    let _provider = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name("io.github.featherwolf.Bathysphere.Hw1.TdpLimit1")
        .unwrap()
        .name("io.github.featherwolf.Bathysphere.Hw1.BatteryChargeLimit1")
        .unwrap()
        .build()
        .await
        .unwrap();
    let hw = SteamOsManager::with_connection(bus.connect().await)
        .with_system_connection(bus.connect().await)
        .with_remote_config_dirs(vec![usr, dir.path().join("etc")]);
    let probe = hw.probe().await.unwrap();
    assert_eq!(probe.tdp, Some(Backend::SteamOsManagerRemote));
    assert_eq!(probe.charge_limit, Some(Backend::SteamOsManagerRemote));
    assert_eq!(probe.fan, Some(Backend::SteamOsManagerRemote));
    assert_eq!(probe.powerstation_on_system_bus, Some(false));
    let tdp = probe.remote(HwInterface::TdpLimit1).unwrap();
    assert_eq!(tdp.has_owner, Some(true));
    assert!(tdp.cooperative);
    assert_eq!(
        probe.backend_id(HwInterface::TdpLimit1).as_deref(),
        Some("steamos-manager-remote:io.github.featherwolf.Bathysphere.Hw1.TdpLimit1")
    );
    let charge = probe.remote(HwInterface::BatteryChargeLimit1).unwrap();
    assert_eq!(
        charge.bus_name.as_deref(),
        Some("io.github.featherwolf.Bathysphere.Hw1.BatteryChargeLimit1")
    );
    let fan = probe.remote(HwInterface::FanControl1).unwrap();
    assert_eq!(fan.bus_name.as_deref(), Some("local.other.Fan"));
    assert_eq!(fan.has_owner, Some(false));
    assert!(!fan.cooperative);
    // A remote reports the threshold itself: 80 reads as 80.
    assert_eq!(hw.charge_limit().await.unwrap().percent, 80);
}

/// steamos-manager's setters return before they write: a late write is waited for, one
/// that never lands is EBUSY naming the backend, and nothing is retried.
#[tokio::test]
async fn setters_read_back() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let limit = Arc::new(Mutex::new(15));
    let service = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(BUS_NAME)
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            LazyTdp {
                limit: limit.clone(),
                apply_after: Some(Duration::from_millis(200)),
                log: log.clone(),
            },
        )
        .unwrap()
        .build()
        .await
        .unwrap();
    let hw = SteamOsManager::with_connection(bus.connect().await)
        .with_read_back(Duration::from_millis(600));
    hw.set_tdp(20).await.unwrap();
    assert_eq!(hw.tdp().await.unwrap().watts, 20);

    // Now the setter never applies.
    service
        .object_server()
        .remove::<LazyTdp, _>(MANAGER_PATH)
        .await
        .unwrap();
    service
        .object_server()
        .at(
            MANAGER_PATH,
            LazyTdp {
                limit: limit.clone(),
                apply_after: None,
                log: log.clone(),
            },
        )
        .await
        .unwrap();
    let start = std::time::Instant::now();
    let err = hw.set_tdp(25).await.unwrap_err();
    assert_eq!(err.code(), "EBUSY", "{err}");
    let msg = err.to_string();
    assert!(
        msg.contains("not applied") && msg.contains("owner: steamos-manager"),
        "{msg}"
    );
    assert!(start.elapsed() >= Duration::from_millis(600));
    assert!(start.elapsed() < Duration::from_secs(3));
    assert_eq!(*log.lock().unwrap(), vec!["TdpLimit=20", "TdpLimit=25"]);

    // Interfaces are introspected on every call: once it is gone, the next call is ENOTSUP.
    service
        .object_server()
        .remove::<LazyTdp, _>(MANAGER_PATH)
        .await
        .unwrap();
    assert_eq!(hw.tdp().await.unwrap_err().code(), "ENOTSUP");
    assert_eq!(hw.set_tdp(20).await.unwrap_err().code(), "ENOTSUP");
}

#[tokio::test]
async fn missing_interfaces_are_unsupported() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let _service = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(BUS_NAME)
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Tdp {
                limit: 10,
                min: 3,
                max: 15,
                log: log.clone(),
            },
        )
        .unwrap()
        .build()
        .await
        .unwrap();
    let hw = SteamOsManager::with_connection(bus.connect().await);
    let probe = hw.probe().await.unwrap();
    assert_eq!(probe.tdp, Some(Backend::SteamOsManager));
    assert_eq!(probe.gpu, None);
    assert_eq!(probe.profile, None);
    assert_eq!(probe.charge_limit, None);
    assert!(probe.relayed_interfaces.is_empty());
    assert_eq!(
        probe.powerstation_on_system_bus, None,
        "not checked when nothing is relayed"
    );

    assert_eq!(hw.tdp().await.unwrap().watts, 10);
    for err in [
        hw.gpu().await.unwrap_err(),
        hw.set_gpu("auto", None).await.unwrap_err(),
        hw.profile().await.unwrap_err(),
        hw.set_profile("balanced").await.unwrap_err(),
        hw.charge_limit().await.unwrap_err(),
        hw.set_charge_limit(80).await.unwrap_err(),
        hw.gpu_power_profile().await.unwrap_err(),
        hw.set_gpu_power_profile("video").await.unwrap_err(),
        hw.cpu_boost().await.unwrap_err(),
        hw.set_cpu_boost(true).await.unwrap_err(),
        hw.governor().await.unwrap_err(),
        hw.set_governor("performance").await.unwrap_err(),
        hw.fan().await.unwrap_err(),
        hw.set_fan("os").await.unwrap_err(),
    ] {
        assert_eq!(err.code(), "ENOTSUP", "{err}");
    }
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn no_service_on_the_bus() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let hw = SteamOsManager::with_connection(bus.connect().await);
    let probe = hw.probe().await.unwrap();
    assert!(!probe.service_present);
    assert!(HwInterface::ALL.iter().all(|i| !probe.supports(*i)));
    assert_eq!(hw.tdp().await.unwrap_err().code(), "ENOTSUP");
    assert_eq!(hw.set_tdp(10).await.unwrap_err().code(), "ENOTSUP");
}

#[tokio::test]
async fn inactive_tdp_manager_is_unsupported() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    // steamos-manager's getters answer 0 when the TDP manager is not active.
    let _service = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(BUS_NAME)
        .unwrap()
        .serve_at(
            MANAGER_PATH,
            Tdp {
                limit: 0,
                min: 0,
                max: 0,
                log: log.clone(),
            },
        )
        .unwrap()
        .build()
        .await
        .unwrap();
    let hw = SteamOsManager::with_connection(bus.connect().await);
    assert_eq!(hw.tdp().await.unwrap_err().code(), "ENOTSUP");
    assert_eq!(hw.set_tdp(5).await.unwrap_err().code(), "ENOTSUP");
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn sender_refused_maps_to_eperm() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let _service = full_service(&bus, &log, true).await;
    let hw = SteamOsManager::with_connection(bus.connect().await);
    let err = hw.set_profile("performance").await.unwrap_err();
    assert_eq!(err.code(), "EPERM", "{err}");
}

#[tokio::test]
async fn slow_service_times_out() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let _service = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .name(BUS_NAME)
        .unwrap()
        .serve_at(MANAGER_PATH, SlowTdp)
        .unwrap()
        .build()
        .await
        .unwrap();
    let hw = SteamOsManager::with_connection(bus.connect().await)
        .with_timeout(Duration::from_millis(300));
    let start = std::time::Instant::now();
    let err = hw.tdp().await.unwrap_err();
    assert_eq!(err.code(), "ETIMEDOUT", "{err}");
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn trait_object_over_real_client() {
    let Some(bus) = PrivateBus::start() else {
        return;
    };
    let log: Log = Arc::default();
    let _service = full_service(&bus, &log, false).await;
    let hw: Arc<dyn HardwareControl> =
        Arc::new(SteamOsManager::with_connection(bus.connect().await));
    let hw2 = hw.clone();
    // Concurrent use from several tasks.
    let a = tokio::spawn(async move { hw2.tdp().await });
    let b = hw.gpu().await.unwrap();
    assert_eq!(a.await.unwrap().unwrap().max, 15);
    assert_eq!(b.levels.len(), 5);
}

/// steamos-manager's own user `.service` file has `Exec=/bin/false` (systemd starts it via
/// `SystemdService=`). On a bus without systemd activation, activation fails: the probe must
/// report "not present", not an error.
#[tokio::test]
async fn failed_activation_is_not_present() {
    let dir = tempfile::tempdir().unwrap();
    let services = dir.path().join("services");
    std::fs::create_dir(&services).unwrap();
    std::fs::write(
        services.join("com.steampowered.SteamOSManager1.service"),
        "[D-BUS Service]\nName=com.steampowered.SteamOSManager1\nExec=/bin/false\n",
    )
    .unwrap();
    let Some(bus) = PrivateBus::start_with_services(dir.path(), &services) else {
        return;
    };
    let hw = SteamOsManager::with_connection(bus.connect().await);
    let probe = hw.probe().await.unwrap();
    assert!(!probe.service_present, "{probe:?}");
    assert!(HwInterface::ALL.iter().all(|i| !probe.supports(*i)));
    assert_eq!(hw.tdp().await.unwrap_err().code(), "ENOTSUP");
}
