// SPDX-License-Identifier: GPL-2.0-or-later
//! End-to-end tests of the real SteamOS Manager client against a fake service implemented
//! with zbus on a private `dbus-daemon`. The fake mirrors the property names, types and
//! object layout of steamos-manager's user daemon (`com.steampowered.SteamOSManager1` at
//! `/com/steampowered/SteamOSManager1`).

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bathys_system::steamos_manager::{
    Backend, ChargeLimitState, HardwareControl, HwInterface, SteamOsManager, BUS_NAME,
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

struct Charge {
    level: i32,
    log: Log,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.BatteryChargeLimit1")]
impl Charge {
    #[zbus(property)]
    async fn max_charge_level(&self) -> i32 {
        self.level
    }
    #[zbus(property)]
    async fn set_max_charge_level(&mut self, level: i32) -> fdo::Result<()> {
        log(&self.log, format!("MaxChargeLevel={level}"));
        self.level = level;
        Ok(())
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn suggested_minimum_limit(&self) -> i32 {
        20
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
                level: -1,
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
    assert_eq!(probe.profile, Some(Backend::SteamOsManager));
    assert_eq!(probe.charge_limit, Some(Backend::SteamOsManagerRemote));
    assert_eq!(
        probe.relayed_interfaces,
        vec![HwInterface::BatteryChargeLimit1.dbus_name().to_string()]
    );
    assert_eq!(probe.powerstation_on_system_bus, Some(true));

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

    // Charge limit: -1 means "default" -> percent null; suggested min 20.
    assert_eq!(
        hw.charge_limit().await.unwrap(),
        ChargeLimitState {
            percent: None,
            min: 20,
            max: 100
        }
    );
    assert_eq!(hw.set_charge_limit(19).await.unwrap_err().code(), "EINVAL");
    assert_eq!(hw.set_charge_limit(101).await.unwrap_err().code(), "EINVAL");
    hw.set_charge_limit(80).await.unwrap();
    assert_eq!(hw.charge_limit().await.unwrap().percent, Some(80));
    hw.reset_charge_limit().await.unwrap();
    assert_eq!(hw.charge_limit().await.unwrap().percent, None);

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
            "MaxChargeLevel=-1",
        ]
    );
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
        hw.reset_charge_limit().await.unwrap_err(),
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
