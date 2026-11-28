// SPDX-License-Identifier: GPL-2.0-or-later
//! Hardware control through SteamOS Manager (SPEC §3.3 `system.performance`,
//! `system.battery`, `system.fan`; §5.3 `system.tdp.*`, `system.gpu.*`,
//! `system.gpu.powerProfile.*`, `system.profile.*`, `system.cpuBoost.*`,
//! `system.cpuGovernor.*`, `system.chargeLimit.*`, `system.fan.*`; §11.2).
//!
//! # Which daemon, which bus, which names
//!
//! Verified against steamos-manager `2c51fc8` (Valve GitLab, MIT):
//!
//! - SteamOS Manager is two daemons. The **user daemon** runs as the logged-in user and
//!   owns `com.steampowered.SteamOSManager1` on the **session bus**; it serves the public
//!   interfaces at `/com/steampowered/SteamOSManager1` (and an `ObjectManager` at `/`).
//!   This is what Steam talks to (steamwebhelper embeds gdbus-codegen proxies for every
//!   `com.steampowered.SteamOSManager1.*` interface plus an ObjectManager client).
//! - The **root daemon** owns the same name on the *system* bus and only serves the private
//!   `com.steampowered.SteamOSManager1.RootManager` interface, which the README calls
//!   "a private implementation detail ... clients shouldn't use it directly". This crate
//!   never touches it.
//! - Features are discovered by presence: "if the property is not present on the bus it
//!   means the feature is unsupported" (README). Interfaces can appear and disappear at
//!   runtime (`TdpLimit1` is removed when the performance profile makes TDP limiting
//!   inactive; remote interfaces follow their daemon), so this client never caches a probe.
//!
//! The interfaces used, all as D-Bus **properties** (there are no methods; SPEC §11.2 lists
//! exactly these):
//!
//! | Interface | Knob | Properties (type) | Units |
//! |---|---|---|---|
//! | `TdpLimit1` | `tdp` | `TdpLimit` (u, rw), `TdpLimitMin` (u), `TdpLimitMax` (u) | watts (the amdgpu backend writes `power1_cap` = W × 10⁶) |
//! | `GpuPerformanceLevel1` | `gpu` | `AvailableGpuPerformanceLevels` (as), `GpuPerformanceLevel` (s, rw), `ManualGpuClock` (u, rw), `ManualGpuClockMin` (u), `ManualGpuClockMax` (u) | MHz; the clock only applies at level `manual` |
//! | `GpuPowerProfile1` | `gpuPowerProfile` | `AvailableGpuPowerProfiles` (as), `GpuPowerProfile` (s, rw) | driver profile names |
//! | `PerformanceProfile1` | `profile` | `AvailablePerformanceProfiles` (as), `PerformanceProfile` (s, rw), `SuggestedDefaultPerformanceProfile` (s) | platform-profile names |
//! | `CpuBoost1` | `cpuBoost` | `CpuBoostState` (u, rw: 0 disabled, 1 enabled) | – |
//! | `CpuScaling1` | `governor` | `AvailableCpuScalingGovernors` (as), `CpuScalingGovernor` (s, rw) | cpufreq governor names |
//! | `FanControl1` | `fan` | `FanControlState` (u, rw: 0 BIOS, 1 OS) | reported as the modes `firmware` and `os` |
//! | `BatteryChargeLimit1` | `chargeLimit` | `MaxChargeLevel` (i, rw), `SuggestedMinimumLimit` (i) | percent |
//!
//! Besides these, the client only reads `RemoteInterface1.RemoteInterfaces` and
//! `Manager2.DeviceModel`, uses `org.freedesktop.DBus.Introspectable` and `Properties`, and
//! asks the bus daemons `NameHasOwner`. It never touches `RootManager`, `Storage1`,
//! `FactoryReset1`, `UpdateBios1`, `UpdateDock1`, `SessionManagement1` or `Wifi*` (§11.2).
//!
//! Every getter and setter introspects `/com/steampowered/SteamOSManager1` first and answers
//! [`Error::Unsupported`] when its interface is not there now: steamos-manager adds and
//! removes interfaces at runtime (a remote's name loses its owner, the TDP manager turns
//! off), and nothing is cached.
//!
//! steamos-manager returns `0` from the `TdpLimit*` getters when its TDP manager is not
//! active; a `[0, 0]` range is therefore reported as [`Error::Unsupported`].
//!
//! # Read-back
//!
//! steamos-manager's property setters return before the write happens (the user daemon
//! queues it for the root daemon or a remote), so every setter here polls the property for
//! up to [`DEFAULT_READ_BACK`] (1 s) until it reads the new value, and otherwise fails with
//! [`Error::Busy`] ("not applied ... owner: ..."), naming the backend that answered
//! (`steamos-manager` or `steamos-manager-remote:<bus name>`). A write is never retried.
//!
//! # Charge limit (SPEC §5.3)
//!
//! steamos-manager's root daemon maps `MaxChargeLevel = -1` to a written 0, which is "no
//! limit" only for the Steam Deck's hwmon attribute; on ACPI and oxpec thresholds 0 blocks
//! charging. Its user daemon also reports a level of 0 (and an unreadable one) as -1.
//! Therefore:
//! - `set_charge_limit(100)` means "no limit": it sends `-1` only when `Manager2.DeviceModel`
//!   names a Steam Deck (`steam_deck`), and `100` everywhere else; no other path sends -1.
//! - A level of 0 is reported as 0 except on a Steam Deck, where 0 and -1 mean "no limit" and
//!   are reported as 100. Elsewhere -1 means "unknown" and is [`Error::Unsupported`].
//!
//! # Bounds
//!
//! Every setter re-reads the current bounds and refuses out-of-range values with
//! [`Error::InvalidArgument`] (`EINVAL`) *before* sending anything: SPEC §5.3 says
//! "clamped? no: EINVAL outside \[min,max\]". Real and fake backends share the checks in
//! this module, so they behave identically.
//!
//! # Bazzite and other providers
//!
//! steamos-manager can relay eleven interfaces (among them `TdpLimit1`,
//! `GpuPerformanceLevel1`, `GpuPowerProfile1`, `PerformanceProfile1`, `CpuBoost1`,
//! `FanControl1` and `BatteryChargeLimit1`) to an external **system-bus** daemon registered
//! through a TOML file in `/usr/share/steamos-manager/remotes.d` or
//! `/etc/steamos-manager/remotes.d` (one `[Interface1]` section with `bus_name` and
//! `object_path` per interface; `/etc` is read last and wins); a remote can only fill a hole
//! where no local implementation exists. Relayed interfaces are listed in
//! `RemoteInterface1.RemoteInterfaces`, which does not say who serves them, so the probe
//! reads the same `remotes.d` files (world-readable; only for reporting) and asks the system
//! bus `NameHasOwner` for each configured name ([`RemoteInfo`]). A Hw1 provider's remotes
//! (`io.github.featherwolf.Bathysphere.Hw1.<Interface>`, SPEC §11.6) are also looked up
//! when no file names them, and are marked cooperative.
//!
//! Bazzite's deck images (Deck 44, 2026-08-19, "TDP control is done entirely through the
//! Steam QAM now") install steamos-manager plus a `steamos-manager-powerstation` package
//! and run PowerStation (`org.shadowblip.PowerStation`, system bus) on handhelds matched by
//! `/usr/libexec/hwsupport/powerstation-hardware` (AOKZOE, AYANEO, Ayn, GPD, KONKR,
//! OneXPlayer) and the Framework Desktop; that script says "steamos-manager falls back to
//! the org.shadowblip.PowerStation DBus service". ROG Ally, Legion Go and MSI Claw use
//! steamos-manager's own firmware-attribute/hwmon drivers (`steamos-manager-hardware`),
//! and Valve hardware masks PowerStation. Whether `steamos-manager-powerstation` is a
//! `remotes.d` file or a patched build is **unverified** (no spec file was found), so:
//!
//! - interfaces listed as relayed are reported as [`Backend::SteamOsManagerRemote`], and
//!   [`HardwareProbe::powerstation_on_system_bus`] says whether PowerStation is running;
//! - everything else answered by steamos-manager is [`Backend::SteamOsManager`].
//!
//! Either way the call path is the same public session-bus API Steam uses; Bathysphere
//! never talks to PowerStation, hhd or sysfs directly. (hhd's `hhd.steamos` stub targets a
//! script hook that upstream steamos-manager at `2c51fc8` does not have; Bazzite dropped
//! hhd on 2026-03-16.)

mod dbus;
mod fake;

use std::fmt;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

pub use dbus::{SteamOsManager, DEFAULT_READ_BACK, DEFAULT_REMOTE_CONFIG_DIRS};
pub use fake::{FakeCall, FakeHardware};

/// Well-known bus name of SteamOS Manager (session bus for the public API).
pub const BUS_NAME: &str = "com.steampowered.SteamOSManager1";
/// Object path of the public API.
pub const MANAGER_PATH: &str = "/com/steampowered/SteamOSManager1";
/// Interface listing relayed ("remote") interfaces.
pub const REMOTE_INTERFACE1: &str = "com.steampowered.SteamOSManager1.RemoteInterface1";
/// Interface with `DeviceModel`.
pub const MANAGER2: &str = "com.steampowered.SteamOSManager1.Manager2";
/// Bus name of ShadowBlip PowerStation (system bus), Bazzite's TDP provider on some handhelds.
pub const POWERSTATION_BUS_NAME: &str = "org.shadowblip.PowerStation";
/// Prefix of a Hw1 provider's per-interface remote bus names (SPEC §11.6); remotes under it
/// are cooperative in the §5.3 conflict table.
pub const HW1_REMOTE_PREFIX: &str = "io.github.featherwolf.Bathysphere.Hw1.";
/// GPU performance level that enables `ManualGpuClock` (steamos-manager `StandardGpuPerformanceLevel::Manual`).
pub const GPU_LEVEL_MANUAL: &str = "manual";
/// Highest charge limit steamos-manager's root daemon accepts (`(0..=100).contains(&limit)`).
pub const CHARGE_LIMIT_MAX: u8 = 100;
/// `Manager2.DeviceModel` device id of the Steam Deck (LCD `Jupiter` and OLED `Galileo`),
/// from steamos-manager's `data/devices/steam-deck.toml`.
pub const STEAM_DECK_DEVICE: &str = "steam_deck";
/// Fan modes as reported for `FanControl1` (SPEC §5.3 `system.fan.set`): index = `FanControlState`.
pub const FAN_MODES: [&str; 2] = ["firmware", "os"];

/// The hardware interfaces this crate uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HwInterface {
    /// `com.steampowered.SteamOSManager1.TdpLimit1`
    TdpLimit1,
    /// `com.steampowered.SteamOSManager1.GpuPerformanceLevel1`
    GpuPerformanceLevel1,
    /// `com.steampowered.SteamOSManager1.GpuPowerProfile1`
    GpuPowerProfile1,
    /// `com.steampowered.SteamOSManager1.PerformanceProfile1`
    PerformanceProfile1,
    /// `com.steampowered.SteamOSManager1.CpuBoost1`
    CpuBoost1,
    /// `com.steampowered.SteamOSManager1.CpuScaling1`
    CpuScaling1,
    /// `com.steampowered.SteamOSManager1.FanControl1`
    FanControl1,
    /// `com.steampowered.SteamOSManager1.BatteryChargeLimit1`
    BatteryChargeLimit1,
}

impl HwInterface {
    /// All of them, in SPEC §11.2 knob order.
    pub const ALL: [HwInterface; 8] = [
        HwInterface::TdpLimit1,
        HwInterface::GpuPerformanceLevel1,
        HwInterface::GpuPowerProfile1,
        HwInterface::PerformanceProfile1,
        HwInterface::CpuBoost1,
        HwInterface::BatteryChargeLimit1,
        HwInterface::CpuScaling1,
        HwInterface::FanControl1,
    ];

    /// The interface name without the `com.steampowered.SteamOSManager1.` prefix (the
    /// section name in `remotes.d` files).
    pub fn short_name(self) -> &'static str {
        match self {
            HwInterface::TdpLimit1 => "TdpLimit1",
            HwInterface::GpuPerformanceLevel1 => "GpuPerformanceLevel1",
            HwInterface::GpuPowerProfile1 => "GpuPowerProfile1",
            HwInterface::PerformanceProfile1 => "PerformanceProfile1",
            HwInterface::CpuBoost1 => "CpuBoost1",
            HwInterface::CpuScaling1 => "CpuScaling1",
            HwInterface::FanControl1 => "FanControl1",
            HwInterface::BatteryChargeLimit1 => "BatteryChargeLimit1",
        }
    }

    /// Full D-Bus interface name.
    pub fn dbus_name(self) -> &'static str {
        match self {
            HwInterface::TdpLimit1 => "com.steampowered.SteamOSManager1.TdpLimit1",
            HwInterface::GpuPerformanceLevel1 => {
                "com.steampowered.SteamOSManager1.GpuPerformanceLevel1"
            }
            HwInterface::GpuPowerProfile1 => "com.steampowered.SteamOSManager1.GpuPowerProfile1",
            HwInterface::PerformanceProfile1 => {
                "com.steampowered.SteamOSManager1.PerformanceProfile1"
            }
            HwInterface::CpuBoost1 => "com.steampowered.SteamOSManager1.CpuBoost1",
            HwInterface::CpuScaling1 => "com.steampowered.SteamOSManager1.CpuScaling1",
            HwInterface::FanControl1 => "com.steampowered.SteamOSManager1.FanControl1",
            HwInterface::BatteryChargeLimit1 => {
                "com.steampowered.SteamOSManager1.BatteryChargeLimit1"
            }
        }
    }

    /// The SPEC §11.2 knob id it serves.
    pub fn knob(self) -> &'static str {
        match self {
            HwInterface::TdpLimit1 => "tdp",
            HwInterface::GpuPerformanceLevel1 => "gpu",
            HwInterface::GpuPowerProfile1 => "gpuPowerProfile",
            HwInterface::PerformanceProfile1 => "profile",
            HwInterface::CpuBoost1 => "cpuBoost",
            HwInterface::CpuScaling1 => "governor",
            HwInterface::FanControl1 => "fan",
            HwInterface::BatteryChargeLimit1 => "chargeLimit",
        }
    }

    /// The Hw1 provider's remote bus name for this interface, for the four a provider may
    /// serve (SPEC §11.6).
    pub fn hw1_remote_bus_name(self) -> Option<&'static str> {
        match self {
            HwInterface::TdpLimit1 => Some("io.github.featherwolf.Bathysphere.Hw1.TdpLimit1"),
            HwInterface::GpuPerformanceLevel1 => {
                Some("io.github.featherwolf.Bathysphere.Hw1.GpuPerformanceLevel1")
            }
            HwInterface::GpuPowerProfile1 => {
                Some("io.github.featherwolf.Bathysphere.Hw1.GpuPowerProfile1")
            }
            HwInterface::BatteryChargeLimit1 => {
                Some("io.github.featherwolf.Bathysphere.Hw1.BatteryChargeLimit1")
            }
            _ => None,
        }
    }

    /// The interface with this full D-Bus name.
    pub fn from_dbus_name(name: &str) -> Option<HwInterface> {
        HwInterface::ALL.into_iter().find(|i| i.dbus_name() == name)
    }
}

impl fmt::Display for HwInterface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.dbus_name())
    }
}

/// Which provider answers an interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Backend {
    /// steamos-manager's own implementation (SteamOS; Bazzite on ROG Ally, Legion Go,
    /// MSI Claw and Valve hardware).
    SteamOsManager,
    /// steamos-manager relays the interface to an external daemon from `remotes.d`
    /// (it is listed in `RemoteInterface1.RemoteInterfaces`); see [`HardwareProbe::remotes`]
    /// for who serves it.
    SteamOsManagerRemote,
    /// The in-memory [`FakeHardware`].
    Fake,
}

/// `Manager2.DeviceModel`: steamos-manager's device and variant ids (`unknown` when its
/// device table has no match).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceModel {
    /// Device id, e.g. `steam_deck`, `rog_ally`, `onexplayer_3`.
    pub device: String,
    /// Variant id, e.g. `Jupiter`, `Galileo`.
    pub variant: String,
}

impl DeviceModel {
    /// `true` for a Steam Deck (LCD or OLED).
    pub fn is_steam_deck(&self) -> bool {
        self.device == STEAM_DECK_DEVICE
    }
}

/// Who serves one relayed interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteInfo {
    /// Full interface name, as listed in `RemoteInterfaces`.
    pub interface: String,
    /// The remote's bus name from `remotes.d` (or the Hw1 provider's name when no file
    /// names it and that name has an owner); `None` when unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bus_name: Option<String>,
    /// Whether `bus_name` has an owner on the system bus (`None`: not checked, or the
    /// system bus is unreachable).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub has_owner: Option<bool>,
    /// `true` for a Hw1 provider's remote (`io.github.featherwolf.Bathysphere.Hw1.*`):
    /// cooperative in the §5.3 conflict table.
    pub cooperative: bool,
}

impl RemoteInfo {
    /// SPEC §5.3 `backend` id: `steamos-manager-remote:<bus name>`, or
    /// `steamos-manager-remote` when the bus name is unknown.
    pub fn backend_id(&self) -> String {
        match &self.bus_name {
            Some(b) => format!("steamos-manager-remote:{b}"),
            None => "steamos-manager-remote".to_string(),
        }
    }
}

/// Result of probing which hardware interfaces exist right now.
///
/// Probe again when it matters: interfaces come and go at runtime.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareProbe {
    /// `true` if SteamOS Manager owns (or can be activated as) its bus name.
    pub service_present: bool,
    /// Provider of `TdpLimit1`, if present.
    pub tdp: Option<Backend>,
    /// Provider of `GpuPerformanceLevel1`, if present.
    pub gpu: Option<Backend>,
    /// Provider of `GpuPowerProfile1`, if present.
    pub gpu_power_profile: Option<Backend>,
    /// Provider of `PerformanceProfile1`, if present.
    pub profile: Option<Backend>,
    /// Provider of `CpuBoost1`, if present.
    pub cpu_boost: Option<Backend>,
    /// Provider of `CpuScaling1`, if present.
    pub governor: Option<Backend>,
    /// Provider of `FanControl1`, if present.
    pub fan: Option<Backend>,
    /// Provider of `BatteryChargeLimit1`, if present.
    pub charge_limit: Option<Backend>,
    /// `RemoteInterface1.RemoteInterfaces` verbatim (empty if the interface is absent).
    pub relayed_interfaces: Vec<String>,
    /// Who serves each relayed interface, in `relayed_interfaces` order.
    pub remotes: Vec<RemoteInfo>,
    /// `Manager2.DeviceModel`, when `Manager2` is there.
    pub device_model: Option<DeviceModel>,
    /// Whether `org.shadowblip.PowerStation` has an owner on the system bus. Only checked
    /// when something is relayed; `None` when not checked or the system bus is unreachable.
    pub powerstation_on_system_bus: Option<bool>,
}

impl HardwareProbe {
    /// Provider of `iface`, if present.
    pub fn backend(&self, iface: HwInterface) -> Option<Backend> {
        match iface {
            HwInterface::TdpLimit1 => self.tdp,
            HwInterface::GpuPerformanceLevel1 => self.gpu,
            HwInterface::GpuPowerProfile1 => self.gpu_power_profile,
            HwInterface::PerformanceProfile1 => self.profile,
            HwInterface::CpuBoost1 => self.cpu_boost,
            HwInterface::CpuScaling1 => self.governor,
            HwInterface::FanControl1 => self.fan,
            HwInterface::BatteryChargeLimit1 => self.charge_limit,
        }
    }

    /// `true` if `iface` is present.
    pub fn supports(&self, iface: HwInterface) -> bool {
        self.backend(iface).is_some()
    }

    /// Who serves `iface` if it is relayed.
    pub fn remote(&self, iface: HwInterface) -> Option<&RemoteInfo> {
        self.remotes
            .iter()
            .find(|r| r.interface == iface.dbus_name())
    }

    /// SPEC §5.3 `system.hardware.get` `backend` id for `iface`: `steamos-manager`,
    /// `steamos-manager-remote:<bus name>`, `fake` (the in-memory fake) or `None` when absent.
    pub fn backend_id(&self, iface: HwInterface) -> Option<String> {
        Some(match self.backend(iface)? {
            Backend::SteamOsManager => "steamos-manager".to_string(),
            Backend::SteamOsManagerRemote => self
                .remote(iface)
                .map(RemoteInfo::backend_id)
                .unwrap_or_else(|| "steamos-manager-remote".to_string()),
            Backend::Fake => "fake".to_string(),
        })
    }

    /// `true` when `Manager2.DeviceModel` names a Steam Deck.
    pub fn is_steam_deck(&self) -> bool {
        self.device_model
            .as_ref()
            .is_some_and(DeviceModel::is_steam_deck)
    }

    fn set(&mut self, iface: HwInterface, backend: Option<Backend>) {
        match iface {
            HwInterface::TdpLimit1 => self.tdp = backend,
            HwInterface::GpuPerformanceLevel1 => self.gpu = backend,
            HwInterface::GpuPowerProfile1 => self.gpu_power_profile = backend,
            HwInterface::PerformanceProfile1 => self.profile = backend,
            HwInterface::CpuBoost1 => self.cpu_boost = backend,
            HwInterface::CpuScaling1 => self.governor = backend,
            HwInterface::FanControl1 => self.fan = backend,
            HwInterface::BatteryChargeLimit1 => self.charge_limit = backend,
        }
    }
}

/// `system.tdp.get` result: `{watts, min, max}` (hostd adds `effective` and `capped` from a
/// Hw1 provider's `Describe`, SPEC §11.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TdpState {
    /// Current TDP limit in watts.
    pub watts: u32,
    /// Lowest accepted limit in watts.
    pub min: u32,
    /// Highest accepted limit in watts.
    pub max: u32,
}

/// `system.gpu.get` result: `{level, levels, clockMhz?, min?, max?}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuState {
    /// Current GPU performance level (e.g. `auto`, `manual`, `low`, `high`, `profile_peak`).
    pub level: String,
    /// Levels the device accepts.
    pub levels: Vec<String>,
    /// Manual GPU clock in MHz, when readable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clock_mhz: Option<u32>,
    /// Lowest manual clock in MHz, when reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<u32>,
    /// Highest manual clock in MHz, when reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

/// `system.profile.get` and `system.gpu.powerProfile.get` result: `{profile, available}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileState {
    /// Current profile.
    pub profile: String,
    /// Profiles the device accepts.
    pub available: Vec<String>,
}

/// `system.cpuBoost.get` result: `{enabled}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CpuBoostState {
    /// `CpuBoostState == 1`.
    pub enabled: bool,
}

/// `system.cpuGovernor.get` result: `{governor, available}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GovernorState {
    /// Current cpufreq governor.
    pub governor: String,
    /// Governors the device accepts.
    pub available: Vec<String>,
}

/// `system.fan.get` result: `{mode, modes, reverted?}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanState {
    /// Current mode (`os` or `firmware` for steamos-manager; `auto`, `quiet`, `max` for a Hw1
    /// provider).
    pub mode: String,
    /// Modes the backend accepts.
    pub modes: Vec<String>,
    /// After a Hw1 provider's safety revert: `temperature`, `sensor`, `sleep`, `disconnect`
    /// or `stop`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reverted: Option<String>,
}

/// `system.chargeLimit.get` result: `{percent, min, max}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChargeLimitState {
    /// Current maximum charge level in percent; 100 is "no limit" (module docs).
    pub percent: u8,
    /// Lowest limit a frontend should offer (`SuggestedMinimumLimit`, default 10).
    pub min: u8,
    /// Highest limit (always 100: steamos-manager has no maximum property).
    pub max: u8,
}

/// Hardware control as SPEC §5.3 needs it. Implemented by [`SteamOsManager`] (real) and
/// [`FakeHardware`] (tests, developer machines).
///
/// Getters return [`Error::Unsupported`] when the interface is absent. Setters validate
/// against freshly read bounds and return [`Error::InvalidArgument`] without touching the
/// device when the value is out of range, and [`Error::Busy`] when the value does not read
/// back within the read-back window.
#[async_trait]
pub trait HardwareControl: Send + Sync {
    /// Which interfaces exist now, and who provides them.
    async fn probe(&self) -> Result<HardwareProbe>;

    /// `system.tdp.get`.
    async fn tdp(&self) -> Result<TdpState>;
    /// `system.tdp.set`: `watts` must be within `[min, max]`.
    async fn set_tdp(&self, watts: u32) -> Result<()>;

    /// `system.gpu.get`.
    async fn gpu(&self) -> Result<GpuState>;
    /// `system.gpu.set`: `level` must be one of `levels`; `clock_mhz` requires level
    /// `manual` and must be within the manual clock range. The level is written first,
    /// then the clock (the order steamos-manager's root daemon needs).
    async fn set_gpu(&self, level: &str, clock_mhz: Option<u32>) -> Result<()>;

    /// `system.gpu.powerProfile.get`.
    async fn gpu_power_profile(&self) -> Result<ProfileState>;
    /// `system.gpu.powerProfile.set`: `profile` must be one of `available`.
    async fn set_gpu_power_profile(&self, profile: &str) -> Result<()>;

    /// `system.profile.get`.
    async fn profile(&self) -> Result<ProfileState>;
    /// `system.profile.set`: `profile` must be one of `available`.
    async fn set_profile(&self, profile: &str) -> Result<()>;

    /// `system.cpuBoost.get`.
    async fn cpu_boost(&self) -> Result<CpuBoostState>;
    /// `system.cpuBoost.set`.
    async fn set_cpu_boost(&self, enabled: bool) -> Result<()>;

    /// `system.cpuGovernor.get`.
    async fn governor(&self) -> Result<GovernorState>;
    /// `system.cpuGovernor.set`: `governor` must be one of `available`.
    async fn set_governor(&self, governor: &str) -> Result<()>;

    /// `system.fan.get` through `FanControl1` (modes `firmware` and `os`).
    async fn fan(&self) -> Result<FanState>;
    /// `system.fan.set` through `FanControl1`: `mode` must be one of [`FAN_MODES`].
    async fn set_fan(&self, mode: &str) -> Result<()>;

    /// `system.chargeLimit.get` (module docs for 0, -1 and the Steam Deck).
    async fn charge_limit(&self) -> Result<ChargeLimitState>;
    /// `system.chargeLimit.set`: `percent` must be within `[min, max]`; 100 means "no limit"
    /// (sent as -1 only on a Steam Deck).
    async fn set_charge_limit(&self, percent: u8) -> Result<()>;

    /// `Manager2.DeviceModel`, or `None` when steamos-manager does not serve `Manager2`.
    async fn device_model(&self) -> Result<Option<DeviceModel>>;
}

// ---- shared validation -------------------------------------------------------------

pub(crate) fn tdp_state(watts: u32, min: u32, max: u32) -> Result<TdpState> {
    if max == 0 || min > max {
        return Err(Error::unsupported(format!(
            "TDP limiting is not active (range [{min}, {max}] W)"
        )));
    }
    Ok(TdpState { watts, min, max })
}

pub(crate) fn check_tdp(watts: u32, state: &TdpState) -> Result<()> {
    if watts < state.min || watts > state.max {
        return Err(Error::invalid(format!(
            "TDP {watts} W outside [{}, {}] W",
            state.min, state.max
        )));
    }
    Ok(())
}

pub(crate) fn check_gpu(level: &str, clock_mhz: Option<u32>, state: &GpuState) -> Result<()> {
    if !state.levels.iter().any(|l| l == level) {
        return Err(Error::invalid(format!(
            "GPU performance level {level:?} not in {:?}",
            state.levels
        )));
    }
    if let Some(clock) = clock_mhz {
        if level != GPU_LEVEL_MANUAL {
            return Err(Error::invalid(format!(
                "clockMhz needs level {GPU_LEVEL_MANUAL:?}, not {level:?}"
            )));
        }
        let (Some(min), Some(max)) = (state.min, state.max) else {
            return Err(Error::unsupported("manual GPU clock range not reported"));
        };
        if clock < min || clock > max {
            return Err(Error::invalid(format!(
                "GPU clock {clock} MHz outside [{min}, {max}] MHz"
            )));
        }
    }
    Ok(())
}

pub(crate) fn check_choice(what: &str, value: &str, available: &[String]) -> Result<()> {
    if !available.iter().any(|p| p == value) {
        return Err(Error::invalid(format!(
            "{what} {value:?} not in {available:?}"
        )));
    }
    Ok(())
}

pub(crate) fn check_profile(profile: &str, state: &ProfileState) -> Result<()> {
    check_choice("profile", profile, &state.available)
}

/// `FanControlState` → mode name.
pub(crate) fn fan_state(state: u32) -> Result<FanState> {
    let mode = FAN_MODES
        .get(state as usize)
        .ok_or_else(|| Error::unsupported(format!("unknown FanControlState {state}")))?;
    Ok(FanState {
        mode: (*mode).to_string(),
        modes: FAN_MODES.map(String::from).to_vec(),
        reverted: None,
    })
}

/// Mode name → `FanControlState`.
pub(crate) fn fan_control_value(mode: &str) -> Result<u32> {
    FAN_MODES
        .iter()
        .position(|m| *m == mode)
        .map(|i| i as u32)
        .ok_or_else(|| Error::invalid(format!("fan mode {mode:?} not in {FAN_MODES:?}")))
}

/// Map steamos-manager's `MaxChargeLevel` to a percent (module docs, SPEC §5.3).
pub(crate) fn charge_limit_state(
    level: i32,
    suggested_min: i32,
    steam_deck: bool,
) -> Result<ChargeLimitState> {
    let min = suggested_min.clamp(0, i32::from(CHARGE_LIMIT_MAX)) as u8;
    let percent = match level {
        // The Deck's hwmon attribute: 0 is "no limit"; the user daemon reports it as -1.
        -1 | 0 if steam_deck => CHARGE_LIMIT_MAX,
        -1 => {
            return Err(Error::unsupported(
                "steamos-manager reports the charge limit as unknown (-1)",
            ))
        }
        0..=100 => level as u8,
        _ => {
            return Err(Error::unsupported(format!(
                "steamos-manager reports an invalid charge limit {level}"
            )))
        }
    };
    Ok(ChargeLimitState {
        percent,
        min,
        max: CHARGE_LIMIT_MAX,
    })
}

pub(crate) fn check_charge_limit(percent: u8, state: &ChargeLimitState) -> Result<()> {
    if percent < state.min || percent > state.max {
        return Err(Error::invalid(format!(
            "charge limit {percent}% outside [{}, {}]%",
            state.min, state.max
        )));
    }
    Ok(())
}

/// The `MaxChargeLevel` to send for `percent`: -1 only for "no limit" on a Steam Deck.
pub(crate) fn charge_level_to_send(percent: u8, steam_deck: bool) -> i32 {
    if percent == CHARGE_LIMIT_MAX && steam_deck {
        -1
    } else {
        i32::from(percent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tdp_bounds() {
        assert!(tdp_state(10, 0, 0).unwrap_err().is_unsupported());
        assert!(tdp_state(10, 20, 15).unwrap_err().is_unsupported());
        let s = tdp_state(10, 3, 15).unwrap();
        assert!(check_tdp(3, &s).is_ok());
        assert!(check_tdp(15, &s).is_ok());
        assert_eq!(check_tdp(2, &s).unwrap_err().code(), "EINVAL");
        assert_eq!(check_tdp(16, &s).unwrap_err().code(), "EINVAL");
    }

    #[test]
    fn gpu_bounds() {
        let s = GpuState {
            level: "auto".into(),
            levels: vec!["auto".into(), "low".into(), "manual".into()],
            clock_mhz: Some(1000),
            min: Some(200),
            max: Some(1600),
        };
        assert!(check_gpu("low", None, &s).is_ok());
        assert!(check_gpu("manual", Some(200), &s).is_ok());
        assert!(check_gpu("manual", Some(1600), &s).is_ok());
        assert_eq!(check_gpu("turbo", None, &s).unwrap_err().code(), "EINVAL");
        assert_eq!(
            check_gpu("auto", Some(1000), &s).unwrap_err().code(),
            "EINVAL"
        );
        assert_eq!(
            check_gpu("manual", Some(1601), &s).unwrap_err().code(),
            "EINVAL"
        );
        assert_eq!(
            check_gpu("manual", Some(199), &s).unwrap_err().code(),
            "EINVAL"
        );
        let no_range = GpuState {
            min: None,
            max: None,
            ..s
        };
        assert!(check_gpu("manual", Some(1000), &no_range)
            .unwrap_err()
            .is_unsupported());
        assert!(check_gpu("manual", None, &no_range).is_ok());
    }

    #[test]
    fn charge_limit_mapping() {
        // Off the Deck: 0 is a real 0 (charging blocked), -1 is unknown.
        assert_eq!(
            charge_limit_state(0, 10, false).unwrap(),
            ChargeLimitState {
                percent: 0,
                min: 10,
                max: 100
            }
        );
        assert_eq!(
            charge_limit_state(-1, 10, false).unwrap_err().code(),
            "ENOTSUP"
        );
        // On the Deck: 0 and -1 are "no limit".
        assert_eq!(charge_limit_state(-1, 10, true).unwrap().percent, 100);
        assert_eq!(charge_limit_state(0, 10, true).unwrap().percent, 100);
        assert_eq!(charge_limit_state(80, 10, true).unwrap().percent, 80);
        assert_eq!(
            charge_limit_state(80, 20, false).unwrap(),
            ChargeLimitState {
                percent: 80,
                min: 20,
                max: 100
            }
        );
        assert_eq!(charge_limit_state(80, -5, false).unwrap().min, 0);
        assert!(charge_limit_state(101, 10, false).is_err());
        assert!(charge_limit_state(-2, 10, true).is_err());
        let s = charge_limit_state(80, 20, false).unwrap();
        assert!(check_charge_limit(20, &s).is_ok());
        assert!(check_charge_limit(100, &s).is_ok());
        assert_eq!(check_charge_limit(19, &s).unwrap_err().code(), "EINVAL");
        assert_eq!(check_charge_limit(101, &s).unwrap_err().code(), "EINVAL");
        // -1 is sent only for "no limit" on a Steam Deck.
        assert_eq!(charge_level_to_send(100, true), -1);
        assert_eq!(charge_level_to_send(100, false), 100);
        assert_eq!(charge_level_to_send(80, true), 80);
        assert_eq!(charge_level_to_send(0, false), 0);
    }

    #[test]
    fn profile_membership() {
        let s = ProfileState {
            profile: "balanced".into(),
            available: vec!["low-power".into(), "balanced".into()],
        };
        assert!(check_profile("low-power", &s).is_ok());
        assert_eq!(
            check_profile("performance", &s).unwrap_err().code(),
            "EINVAL"
        );
    }

    #[test]
    fn fan_modes() {
        assert_eq!(fan_state(0).unwrap().mode, "firmware");
        assert_eq!(fan_state(1).unwrap().mode, "os");
        assert!(fan_state(2).unwrap_err().is_unsupported());
        assert_eq!(fan_control_value("os").unwrap(), 1);
        assert_eq!(fan_control_value("firmware").unwrap(), 0);
        assert_eq!(fan_control_value("max").unwrap_err().code(), "EINVAL");
    }

    #[test]
    fn interface_names() {
        for i in HwInterface::ALL {
            assert_eq!(HwInterface::from_dbus_name(i.dbus_name()), Some(i));
            assert!(i.dbus_name().ends_with(i.short_name()));
            if let Some(b) = i.hw1_remote_bus_name() {
                assert!(b.starts_with(HW1_REMOTE_PREFIX));
                assert!(b.ends_with(i.short_name()));
            }
        }
        let mut probe = HardwareProbe {
            tdp: Some(Backend::SteamOsManagerRemote),
            fan: Some(Backend::SteamOsManager),
            remotes: vec![RemoteInfo {
                interface: HwInterface::TdpLimit1.dbus_name().into(),
                bus_name: Some("io.github.featherwolf.Bathysphere.Hw1.TdpLimit1".into()),
                has_owner: Some(true),
                cooperative: true,
            }],
            ..Default::default()
        };
        assert_eq!(
            probe.backend_id(HwInterface::TdpLimit1).as_deref(),
            Some("steamos-manager-remote:io.github.featherwolf.Bathysphere.Hw1.TdpLimit1")
        );
        assert_eq!(
            probe.backend_id(HwInterface::FanControl1).as_deref(),
            Some("steamos-manager")
        );
        assert_eq!(probe.backend_id(HwInterface::CpuBoost1), None);
        probe.remotes.clear();
        assert_eq!(
            probe.backend_id(HwInterface::TdpLimit1).as_deref(),
            Some("steamos-manager-remote")
        );
        assert!(!probe.is_steam_deck());
        probe.device_model = Some(DeviceModel {
            device: "steam_deck".into(),
            variant: "Galileo".into(),
        });
        assert!(probe.is_steam_deck());
    }

    #[test]
    fn json_shapes() {
        let g = GpuState {
            level: "auto".into(),
            levels: vec!["auto".into()],
            clock_mhz: None,
            min: None,
            max: None,
        };
        assert_eq!(
            serde_json::to_value(&g).unwrap(),
            serde_json::json!({"level": "auto", "levels": ["auto"]})
        );
        let g = GpuState {
            clock_mhz: Some(800),
            min: Some(200),
            max: Some(1600),
            ..g
        };
        assert_eq!(
            serde_json::to_value(&g).unwrap(),
            serde_json::json!({"level": "auto", "levels": ["auto"], "clockMhz": 800, "min": 200, "max": 1600})
        );
        assert_eq!(
            serde_json::to_value(TdpState {
                watts: 10,
                min: 3,
                max: 15
            })
            .unwrap(),
            serde_json::json!({"watts": 10, "min": 3, "max": 15})
        );
        assert_eq!(
            serde_json::to_value(charge_limit_state(-1, 10, true).unwrap()).unwrap(),
            serde_json::json!({"percent": 100, "min": 10, "max": 100})
        );
        assert_eq!(
            serde_json::to_value(fan_state(1).unwrap()).unwrap(),
            serde_json::json!({"mode": "os", "modes": ["firmware", "os"]})
        );
        assert_eq!(
            serde_json::to_value(CpuBoostState { enabled: true }).unwrap(),
            serde_json::json!({"enabled": true})
        );
        assert_eq!(
            serde_json::to_value(GovernorState {
                governor: "powersave".into(),
                available: vec!["performance".into(), "powersave".into()]
            })
            .unwrap(),
            serde_json::json!({"governor": "powersave", "available": ["performance", "powersave"]})
        );
    }
}
