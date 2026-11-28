// SPDX-License-Identifier: GPL-2.0-or-later
//! Hardware control through SteamOS Manager (SPEC §3.3 `system.performance`,
//! `system.battery`; §5.3 `system.tdp.*`, `system.gpu.*`, `system.profile.*`,
//! `system.chargeLimit.*`).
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
//! The four interfaces used, all as D-Bus **properties** (there are no methods):
//!
//! | Interface | Properties (type) | Units |
//! |---|---|---|
//! | `TdpLimit1` | `TdpLimit` (u, rw), `TdpLimitMin` (u), `TdpLimitMax` (u) | watts (the amdgpu backend writes `power1_cap` = W × 10⁶) |
//! | `GpuPerformanceLevel1` | `AvailableGpuPerformanceLevels` (as), `GpuPerformanceLevel` (s, rw), `ManualGpuClock` (u, rw), `ManualGpuClockMin` (u), `ManualGpuClockMax` (u) | MHz; the clock only applies at level `manual` |
//! | `PerformanceProfile1` | `AvailablePerformanceProfiles` (as), `PerformanceProfile` (s, rw), `SuggestedDefaultPerformanceProfile` (s) | platform-profile names |
//! | `BatteryChargeLimit1` | `MaxChargeLevel` (i, rw; `-1` = reset to default), `SuggestedMinimumLimit` (i) | percent; the root daemon accepts 0..=100 |
//!
//! Besides these, the client only reads `RemoteInterface1.RemoteInterfaces` (to report
//! which provider answers, see [`Backend`]), uses `org.freedesktop.DBus.Introspectable`
//! and `Properties`, and asks the bus daemons `NameHasOwner`.
//!
//! steamos-manager returns `0` from the `TdpLimit*` getters when its TDP manager is not
//! active; a `[0, 0]` range is therefore reported as [`Error::Unsupported`].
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
//! steamos-manager can relay eleven interfaces (among them all four used here) to an
//! external system-bus daemon registered through a TOML file in
//! `/usr/share/steamos-manager/remotes.d` or `/etc/steamos-manager/remotes.d`; a remote
//! can only fill a hole where no local implementation exists. Relayed interfaces are
//! listed in `RemoteInterface1.RemoteInterfaces`.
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

pub use dbus::SteamOsManager;
pub use fake::{FakeCall, FakeHardware};

/// Well-known bus name of SteamOS Manager (session bus for the public API).
pub const BUS_NAME: &str = "com.steampowered.SteamOSManager1";
/// Object path of the public API.
pub const MANAGER_PATH: &str = "/com/steampowered/SteamOSManager1";
/// Interface listing relayed ("remote") interfaces.
pub const REMOTE_INTERFACE1: &str = "com.steampowered.SteamOSManager1.RemoteInterface1";
/// Bus name of ShadowBlip PowerStation (system bus), Bazzite's TDP provider on some handhelds.
pub const POWERSTATION_BUS_NAME: &str = "org.shadowblip.PowerStation";
/// GPU performance level that enables `ManualGpuClock` (steamos-manager `StandardGpuPerformanceLevel::Manual`).
pub const GPU_LEVEL_MANUAL: &str = "manual";
/// Highest charge limit steamos-manager's root daemon accepts (`(0..=100).contains(&limit)`).
pub const CHARGE_LIMIT_MAX: u8 = 100;

/// The four hardware interfaces this crate uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HwInterface {
    /// `com.steampowered.SteamOSManager1.TdpLimit1`
    TdpLimit1,
    /// `com.steampowered.SteamOSManager1.GpuPerformanceLevel1`
    GpuPerformanceLevel1,
    /// `com.steampowered.SteamOSManager1.PerformanceProfile1`
    PerformanceProfile1,
    /// `com.steampowered.SteamOSManager1.BatteryChargeLimit1`
    BatteryChargeLimit1,
}

impl HwInterface {
    /// All four, in a stable order.
    pub const ALL: [HwInterface; 4] = [
        HwInterface::TdpLimit1,
        HwInterface::GpuPerformanceLevel1,
        HwInterface::PerformanceProfile1,
        HwInterface::BatteryChargeLimit1,
    ];

    /// Full D-Bus interface name.
    pub fn dbus_name(self) -> &'static str {
        match self {
            HwInterface::TdpLimit1 => "com.steampowered.SteamOSManager1.TdpLimit1",
            HwInterface::GpuPerformanceLevel1 => {
                "com.steampowered.SteamOSManager1.GpuPerformanceLevel1"
            }
            HwInterface::PerformanceProfile1 => {
                "com.steampowered.SteamOSManager1.PerformanceProfile1"
            }
            HwInterface::BatteryChargeLimit1 => {
                "com.steampowered.SteamOSManager1.BatteryChargeLimit1"
            }
        }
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
    /// (it is listed in `RemoteInterface1.RemoteInterfaces`). On Bazzite this is expected
    /// to be PowerStation; see [`HardwareProbe::powerstation_on_system_bus`].
    SteamOsManagerRemote,
    /// The in-memory [`FakeHardware`].
    Fake,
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
    /// Provider of `PerformanceProfile1`, if present.
    pub profile: Option<Backend>,
    /// Provider of `BatteryChargeLimit1`, if present.
    pub charge_limit: Option<Backend>,
    /// `RemoteInterface1.RemoteInterfaces` verbatim (empty if the interface is absent).
    pub relayed_interfaces: Vec<String>,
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
            HwInterface::PerformanceProfile1 => self.profile,
            HwInterface::BatteryChargeLimit1 => self.charge_limit,
        }
    }

    /// `true` if `iface` is present.
    pub fn supports(&self, iface: HwInterface) -> bool {
        self.backend(iface).is_some()
    }

    fn set(&mut self, iface: HwInterface, backend: Option<Backend>) {
        match iface {
            HwInterface::TdpLimit1 => self.tdp = backend,
            HwInterface::GpuPerformanceLevel1 => self.gpu = backend,
            HwInterface::PerformanceProfile1 => self.profile = backend,
            HwInterface::BatteryChargeLimit1 => self.charge_limit = backend,
        }
    }
}

/// `system.tdp.get` result: `{watts, min, max}`.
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

/// `system.profile.get` result: `{profile, available}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileState {
    /// Current performance profile.
    pub profile: String,
    /// Profiles the device accepts.
    pub available: Vec<String>,
}

/// `system.chargeLimit.get` result: `{percent, min, max}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChargeLimitState {
    /// Current maximum charge level in percent; `null` when steamos-manager reports `-1`
    /// (default / not set / firmware cannot tell, e.g. asus-wmi before the first write).
    pub percent: Option<u8>,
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
/// device when the value is out of range.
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

    /// `system.profile.get`.
    async fn profile(&self) -> Result<ProfileState>;
    /// `system.profile.set`: `profile` must be one of `available`.
    async fn set_profile(&self, profile: &str) -> Result<()>;

    /// `system.chargeLimit.get`.
    async fn charge_limit(&self) -> Result<ChargeLimitState>;
    /// `system.chargeLimit.set`: `percent` must be within `[min, max]`.
    async fn set_charge_limit(&self, percent: u8) -> Result<()>;
    /// Reset the charge limit to the device default (`MaxChargeLevel = -1`).
    async fn reset_charge_limit(&self) -> Result<()>;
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

pub(crate) fn check_profile(profile: &str, state: &ProfileState) -> Result<()> {
    if !state.available.iter().any(|p| p == profile) {
        return Err(Error::invalid(format!(
            "performance profile {profile:?} not in {:?}",
            state.available
        )));
    }
    Ok(())
}

pub(crate) fn charge_limit_state(level: i32, suggested_min: i32) -> ChargeLimitState {
    let min = suggested_min.clamp(0, i32::from(CHARGE_LIMIT_MAX)) as u8;
    let percent = (1..=i32::from(CHARGE_LIMIT_MAX))
        .contains(&level)
        .then_some(level as u8);
    ChargeLimitState {
        percent,
        min,
        max: CHARGE_LIMIT_MAX,
    }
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
        assert_eq!(
            charge_limit_state(-1, 10),
            ChargeLimitState {
                percent: None,
                min: 10,
                max: 100
            }
        );
        assert_eq!(charge_limit_state(0, 10).percent, None);
        assert_eq!(
            charge_limit_state(80, 20),
            ChargeLimitState {
                percent: Some(80),
                min: 20,
                max: 100
            }
        );
        assert_eq!(charge_limit_state(80, -5).min, 0);
        let s = charge_limit_state(80, 20);
        assert!(check_charge_limit(20, &s).is_ok());
        assert!(check_charge_limit(100, &s).is_ok());
        assert_eq!(check_charge_limit(19, &s).unwrap_err().code(), "EINVAL");
        assert_eq!(check_charge_limit(101, &s).unwrap_err().code(), "EINVAL");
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
            serde_json::to_value(charge_limit_state(-1, 10)).unwrap(),
            serde_json::json!({"percent": null, "min": 10, "max": 100})
        );
    }
}
