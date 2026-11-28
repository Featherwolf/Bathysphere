// SPDX-License-Identifier: GPL-2.0-or-later
//! Client of a Hw1 hardware provider (SPEC §11.5, `schemas/hw1.xml`).
//!
//! A provider is a separately installed system package (for the ONEXPLAYER 3, `oxp3-hw`)
//! that runs as its own non-root system user and owns `io.github.featherwolf.Bathysphere.Hw1`
//! on the system bus. hostd is its only Bathysphere client and uses it for the leased knobs
//! `boost`, `epp`, `cpuLimits`, `socBalance`, `gpuRange`, `fan` (unless steamos-manager has
//! `FanControl1`) and `chargeBehaviour`, and for `packageW`. Steam-owned knobs the provider
//! serves (`tdp`, `gpu`, `gpuPowerProfile`, `chargeLimit`) are reached through
//! steamos-manager's relay ([`crate::steamos_manager`]), never directly.
//!
//! # Checked against `schemas/hw1.xml`
//!
//! The file is compiled in ([`schema`]). Every call introspects the provider's object and
//! compares the interface it is about to use with the file (member names, argument and
//! property types, directions, access, `const` annotations); a mismatch is
//! [`Error::Unsupported`] and nothing is called. A provider is used at all only when it is
//! *recognised* (§11.5): its `ApiVersion` is one hostd knows ([`KNOWN_API_VERSIONS`]), its
//! `DeviceId` has an entry in hostd's own table ([`crate::hw_bounds`]), and it is not
//! revoked (the predicate given to [`Hw1Client::with_revocation`]). Nothing is cached.
//!
//! # Bounds
//!
//! Setters read the provider's current bounds and intersect them with hostd's table for the
//! provider's `DeviceId`; a value outside either is [`Error::InvalidArgument`] and nothing is
//! sent (§11.3: never clamped). The provider checks again and answers `InvalidArgs`.
//!
//! # Errors (the §11.5 table)
//!
//! | D-Bus error | [`Error`] | code |
//! |---|---|---|
//! | `org.freedesktop.DBus.Error.InvalidArgs` | `InvalidArgument` | `EINVAL` |
//! | `org.freedesktop.DBus.Error.AccessDenied` | `Busy("session not active: ...")` | `EBUSY` |
//! | `org.freedesktop.DBus.Error.LimitsExceeded` | `RateLimited` | `ERATE` |
//! | `…Hw1.Error.Busy` | `Busy` (the message names the co-writer, lease holder or condition) | `EBUSY` |
//! | `…Hw1.Error.NotApplied` | `Busy("not applied: <knob>=<observed>")` | `EBUSY` |
//! | `…Hw1.Error.Locked` | `Busy("locked: ...")` | `EBUSY` |
//! | `…Hw1.Error.NotSupported` | `Unsupported` (the `Describe` reason) | `ENOTSUP` |
//! | `…Hw1.Error.Disabled` | `Unsupported("provider disabled ...")` | `ENOTSUP` |
//! | anything else | as [`Error::from`] (`EINTERNAL`, or `ENOTSUP` when the object is gone) | |

mod client;
pub mod fake;
pub mod schema;

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::hw_bounds::DeviceBounds;
pub use crate::steamos_manager::FanState;

pub use client::{Hw1Client, RevocationCheck};
pub use fake::{FakeHw1, Fault};

/// The provider's main bus name (system bus); one provider per machine.
pub const BUS_NAME: &str = "io.github.featherwolf.Bathysphere.Hw1";
/// The object with the Hw1 interfaces.
pub const PATH: &str = "/io/github/featherwolf/Bathysphere/Hw1";
/// The child object with the steamos-manager remotes.
pub const REMOTES_PATH: &str = "/io/github/featherwolf/Bathysphere/Hw1/SteamOSManager";
/// Prefix of every Hw1 interface (and error) name.
pub const PREFIX: &str = "io.github.featherwolf.Bathysphere.Hw1.";
/// `ApiVersion`s this hostd implements.
pub const KNOWN_API_VERSIONS: &[u32] = &[1];

/// Hw1 interface names.
pub mod iface {
    /// Identity, Describe, Release, TakeControl, Changed.
    pub const PROVIDER1: &str = "io.github.featherwolf.Bathysphere.Hw1.Provider1";
    /// Boost (PL2).
    pub const POWER_LIMITS1: &str = "io.github.featherwolf.Bathysphere.Hw1.PowerLimits1";
    /// EPP per core type.
    pub const CPU_ENERGY1: &str = "io.github.featherwolf.Bathysphere.Hw1.CpuEnergy1";
    /// CPU caps and floor.
    pub const CPU_LIMITS1: &str = "io.github.featherwolf.Bathysphere.Hw1.CpuLimits1";
    /// SoC slider.
    pub const SOC_BALANCE1: &str = "io.github.featherwolf.Bathysphere.Hw1.SocBalance1";
    /// GPU auto range.
    pub const GPU_RANGE1: &str = "io.github.featherwolf.Bathysphere.Hw1.GpuRange1";
    /// Fan mode.
    pub const FAN_MODE1: &str = "io.github.featherwolf.Bathysphere.Hw1.FanMode1";
    /// Charge behaviour.
    pub const BATTERY_CHARGE_BEHAVIOUR1: &str =
        "io.github.featherwolf.Bathysphere.Hw1.BatteryChargeBehaviour1";
    /// Package power samples.
    pub const PACKAGE_POWER1: &str = "io.github.featherwolf.Bathysphere.Hw1.PackagePower1";
    /// All nine, in `schemas/hw1.xml` order.
    pub const ALL: [&str; 9] = [
        PROVIDER1,
        POWER_LIMITS1,
        CPU_ENERGY1,
        CPU_LIMITS1,
        SOC_BALANCE1,
        GPU_RANGE1,
        FAN_MODE1,
        BATTERY_CHARGE_BEHAVIOUR1,
        PACKAGE_POWER1,
    ];
}

/// Hw1 error names.
pub mod error_name {
    /// Co-writer, lease holder or condition.
    pub const BUSY: &str = "io.github.featherwolf.Bathysphere.Hw1.Error.Busy";
    /// Read-back mismatch.
    pub const NOT_APPLIED: &str = "io.github.featherwolf.Bathysphere.Hw1.Error.NotApplied";
    /// A RAPL constraint refused writes.
    pub const LOCKED: &str = "io.github.featherwolf.Bathysphere.Hw1.Error.Locked";
    /// Not available now.
    pub const NOT_SUPPORTED: &str = "io.github.featherwolf.Bathysphere.Hw1.Error.NotSupported";
    /// The kill switch exists.
    pub const DISABLED: &str = "io.github.featherwolf.Bathysphere.Hw1.Error.Disabled";
}

/// The knob ids a provider may serve, in SPEC §11.2 order.
pub const KNOBS: [&str; 12] = [
    "tdp",
    "gpu",
    "gpuPowerProfile",
    "chargeLimit",
    "boost",
    "epp",
    "cpuLimits",
    "socBalance",
    "gpuRange",
    "fan",
    "chargeBehaviour",
    "packagePower",
];

/// The provider-leased knobs (Release and TakeControl take these).
pub const LEASED_KNOBS: [&str; 7] = [
    "boost",
    "epp",
    "cpuLimits",
    "socBalance",
    "gpuRange",
    "fan",
    "chargeBehaviour",
];

/// `Provider1.Changed` reasons (`schemas/hw1.xml`); an unknown one is treated as `set`.
pub const CHANGE_REASONS: [&str; 14] = [
    "set",
    "released",
    "reasserted-ac",
    "reasserted-resume",
    "overridden",
    "reverted-temperature",
    "reverted-sensor",
    "reverted-sleep",
    "reverted-disconnect",
    "reverted-stop",
    "capped-battery",
    "raised-with-sustained",
    "available",
    "unavailable",
];

/// `Describe(knob)` as a typed record (`schemas/hw1.xml` Describe keys). Values whose type
/// depends on the knob are JSON.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KnobDescription {
    /// Usable now.
    pub available: bool,
    /// `""`, `kernel`, `grants`, `locked`, `device`, `disabled` or `busy:<co-writer>`.
    pub reason: String,
    /// Unit of min, max and numeric values.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Lower bound of the main number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min: Option<u32>,
    /// Upper bound of the main number.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
    /// Allowed choices.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub values: Option<Vec<String>>,
    /// The held value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    /// What the hardware applies now when it differs (tdp, boost).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effective: Option<serde_json::Value>,
    /// What Release restores (leased knobs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<serde_json::Value>,
    /// The lease holder's unique bus name, or `""` (leased knobs).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lease: Option<String>,
    /// Another writer won twice in a row; the provider stopped re-asserting.
    pub overridden: bool,
    /// Where the bound comes from (shown, never parsed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// `volatile`, `lease` or `persisted`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub persistence: Option<String>,
}

/// `system.boost.get`: `{mode, modes, watts, offsetW, min, max, offsetMax, effective}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoostState {
    /// `firmware`, `follow` or `manual`.
    pub mode: String,
    /// `AvailableBoostModes`.
    pub modes: Vec<String>,
    /// `BoostLimit` (W).
    pub watts: u32,
    /// `BoostOffset` (W).
    pub offset_w: u32,
    /// Smallest manual limit (W), intersected with hostd's table.
    pub min: u32,
    /// Largest PL2 (W), intersected with hostd's table.
    pub max: u32,
    /// Largest follow offset (W), intersected with hostd's table.
    pub offset_max: u32,
    /// `EffectiveBoostLimit`: the PL2 held now (W).
    pub effective: u32,
}

/// `system.boost.set` params: `{mode, watts?, offsetW?}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoostSet {
    /// One of `modes`.
    pub mode: String,
    /// Only with `manual`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watts: Option<u32>,
    /// Only with `follow`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset_w: Option<u32>,
}

/// `system.epp.get`: `{byType, types, available}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EppState {
    /// Preference per core type (without `all`).
    pub by_type: BTreeMap<String, String>,
    /// `CoreTypes` (`all` first).
    pub types: Vec<String>,
    /// `AvailableEnergyPreferences`.
    pub available: Vec<String>,
}

/// `system.cpuLimits.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuLimitsState {
    /// `MaxPerfPct`.
    pub max_perf_pct: u32,
    /// `MinPerfPct`.
    pub min_perf_pct: u32,
    /// `MaxPerfPctMin`, raised to hostd's table.
    pub max_perf_pct_min: u32,
    /// `CoreTypeMaxFreq` (MHz).
    pub core_type_max_mhz: BTreeMap<String, u32>,
    /// `CoreTypeFreqRange` (MHz) as `[min, max]`.
    pub core_type_range: BTreeMap<String, [u32; 2]>,
}

/// `system.cpuLimits.set` params (at least one field).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuLimitsSet {
    /// In `[maxPerfPctMin, 100]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_perf_pct: Option<u32>,
    /// At most min(the device's AC floor cap, the resulting maximum); AC only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_perf_pct: Option<u32>,
    /// Core type → MHz, inside `coreTypeRange`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_type_max_mhz: Option<BTreeMap<String, u32>>,
}

/// `system.socBalance.get`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SocBalanceState {
    /// `Balance`.
    pub balance: u32,
    /// `Offset`.
    pub offset: u32,
    /// `BalanceMin` (intersected).
    pub balance_min: u32,
    /// `BalanceMax` (intersected).
    pub balance_max: u32,
    /// `OffsetMax` (intersected).
    pub offset_max: u32,
    /// The platform profile is `balanced`, so the values are in effect.
    pub active: bool,
}

/// `system.gpu.range.get`: `{minMhz, maxMhz, floorMhz, ceilMhz}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuRangeState {
    /// `AutoMinFreq`.
    pub min_mhz: u32,
    /// `AutoMaxFreq`.
    pub max_mhz: u32,
    /// `FreqMin` (rpn).
    pub floor_mhz: u32,
    /// `FreqMax` (rp0).
    pub ceil_mhz: u32,
}

/// `system.chargeBehaviour.get`: `{value, available}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChargeBehaviourState {
    /// `ChargeBehaviour`.
    pub value: String,
    /// `AvailableChargeBehaviours` ∩ the never-offered rule.
    pub available: Vec<String>,
}

/// `PackagePower1.Sample`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackagePower {
    /// Average package power over the window, rounded to 100 mW.
    pub milliwatts: u32,
    /// The window, at least 1000 ms.
    pub window_ms: u32,
}

impl PackagePower {
    /// `system.sensors.read` `packageW`: watts rounded to 0.1 W.
    pub fn watts(&self) -> f64 {
        (f64::from(self.milliwatts) / 100.0).round() / 10.0
    }
}

/// A `Provider1.Changed` signal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    /// Knob id.
    pub knob: String,
    /// One of [`CHANGE_REASONS`] (unknown reasons are mapped to `set`).
    pub reason: String,
}

/// SPEC §5.3 provider `state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderState {
    /// Recognised and usable.
    Ok,
    /// Unknown ApiVersion or DeviceId, malformed identity, or an interface that does not
    /// match `schemas/hw1.xml`.
    Unrecognised,
    /// Revoked by the catalog or hostd's shipped table.
    Revoked,
    /// The provider's kill switch exists.
    Disabled,
    /// Some knobs are unavailable because their grants are missing.
    GrantsMissing,
}

/// How one interface compares with `schemas/hw1.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceCheck {
    /// Interface name.
    pub name: String,
    /// Exported by the provider.
    pub present: bool,
    /// Differences from the schema (empty = matches).
    pub problems: Vec<String>,
}

/// A remote bus name of the provider (§11.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteName {
    /// The steamos-manager interface (short name, e.g. `TdpLimit1`).
    pub interface: String,
    /// `io.github.featherwolf.Bathysphere.Hw1.<interface>`.
    pub bus_name: String,
    /// The name has an owner.
    pub owned: bool,
    /// Owned by the same connection as the main name.
    pub same_owner: bool,
}

/// Everything hostd learns from a provider, for routing and health.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hw1Probe {
    /// The main name has an owner.
    pub present: bool,
    /// The owner's unique name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unique_name: Option<String>,
    /// `ApiVersion`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_version: Option<u32>,
    /// `ProviderName`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_name: Option<String>,
    /// `ProviderVersion`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_version: Option<String>,
    /// `DeviceId`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    /// `Knobs`: available now.
    pub knobs: Vec<String>,
    /// Why each of the other §11.2 provider knobs is unavailable (`Describe` reason).
    pub unavailable: BTreeMap<String, String>,
    /// The nine Hw1 interfaces and the four remotes against the schema.
    pub interfaces: Vec<InterfaceCheck>,
    /// The four remote names.
    pub remotes: Vec<RemoteName>,
    /// Provider ranges wider than hostd's table (health warnings).
    pub bounds_warnings: Vec<String>,
    /// Problems that make the provider unrecognised.
    pub problems: Vec<String>,
}

impl Hw1Probe {
    /// The SPEC §5.3 provider state, given whether hostd's revocation data revokes
    /// `(ProviderName, ProviderVersion)`. `None` when no provider is installed.
    pub fn state(&self, is_revoked: impl Fn(&str, &str) -> bool) -> Option<ProviderState> {
        if !self.present {
            return None;
        }
        if !self.problems.is_empty() {
            return Some(ProviderState::Unrecognised);
        }
        if let (Some(n), Some(v)) = (&self.provider_name, &self.provider_version) {
            if is_revoked(n, v) {
                return Some(ProviderState::Revoked);
            }
        }
        if !self.unavailable.is_empty() && self.unavailable.values().all(|r| r == "disabled") {
            return Some(ProviderState::Disabled);
        }
        if self.unavailable.values().any(|r| r == "grants") {
            return Some(ProviderState::GrantsMissing);
        }
        Some(ProviderState::Ok)
    }

    /// The interface check for `name`.
    pub fn interface(&self, name: &str) -> Option<&InterfaceCheck> {
        self.interfaces.iter().find(|i| i.name == name)
    }
}

/// Identity problems that make a provider unrecognised (§11.5), empty when it is fine.
pub fn identity_problems(
    api_version: Option<u32>,
    name: Option<&str>,
    version: Option<&str>,
    device_id: Option<&str>,
) -> Vec<String> {
    let mut out = Vec::new();
    match api_version {
        Some(v) if KNOWN_API_VERSIONS.contains(&v) => {}
        Some(v) => out.push(format!(
            "ApiVersion {v} is not one hostd knows {KNOWN_API_VERSIONS:?}"
        )),
        None => out.push("no ApiVersion".into()),
    }
    match name {
        Some(n) if is_slug(n, 32) => {}
        other => out.push(format!(
            "ProviderName {other:?} does not match ^[a-z0-9][a-z0-9-]{{0,31}}$"
        )),
    }
    match version {
        Some(v) if v.len() <= 64 && is_semver(v) => {}
        other => out.push(format!("ProviderVersion {other:?} is not semver")),
    }
    match device_id {
        Some(d) if is_slug(d, 64) && crate::hw_bounds::by_id(d).is_some() => {}
        Some(d) if is_slug(d, 64) => out.push(format!(
            "DeviceId {d:?} has no entry in hostd's device table"
        )),
        other => out.push(format!(
            "DeviceId {other:?} does not match ^[a-z0-9][a-z0-9-]{{0,63}}$"
        )),
    }
    out
}

/// `^[a-z0-9][a-z0-9-]{0,max-1}$`.
fn is_slug(s: &str, max: usize) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= max
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// A semver 2.0 version (`MAJOR.MINOR.PATCH[-pre][+build]`, no leading zeros).
pub(crate) fn is_semver(s: &str) -> bool {
    let (core, rest) = match s.find(['-', '+']) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    };
    let nums: Vec<&str> = core.split('.').collect();
    let num_ok = |n: &str| {
        !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()) && (n == "0" || !n.starts_with('0'))
    };
    if nums.len() != 3 || !nums.iter().all(|n| num_ok(n)) {
        return false;
    }
    let ident_ok = |p: &str| {
        !p.is_empty()
            && p.split('.')
                .all(|i| !i.is_empty() && i.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-'))
    };
    let (pre, build) = match rest.find('+') {
        Some(i) => (&rest[..i], Some(&rest[i + 1..])),
        None => (rest, None),
    };
    let pre_ok = pre.is_empty() || pre.strip_prefix('-').is_some_and(ident_ok);
    let build_ok = build.is_none_or(ident_ok);
    pre_ok && build_ok
}

/// Hw1 knobs as hostd uses them. Implemented by [`Hw1Client`] (real) and [`FakeHw1`].
///
/// Getters are [`Error::Unsupported`] when no recognised provider serves the knob now;
/// setters validate against the provider's bounds intersected with hostd's table first.
#[async_trait]
pub trait Hw1Control: Send + Sync {
    /// Identity, knobs, schema checks, remotes.
    async fn probe(&self) -> Result<Hw1Probe>;
    /// `Describe(knob)`.
    async fn describe(&self, knob: &str) -> Result<KnobDescription>;
    /// `Release(knobs)`; empty = everything this connection holds.
    async fn release(&self, knobs: &[String]) -> Result<()>;
    /// `TakeControl(knobs)`.
    async fn take_control(&self, knobs: &[String]) -> Result<()>;
    /// `system.boost.get`.
    async fn boost(&self) -> Result<BoostState>;
    /// `system.boost.set`; returns the effective PL2 (W).
    async fn set_boost(&self, set: &BoostSet) -> Result<u32>;
    /// `system.epp.get`.
    async fn epp(&self) -> Result<EppState>;
    /// `system.epp.set`.
    async fn set_epp(&self, by_type: &BTreeMap<String, String>) -> Result<()>;
    /// `system.cpuLimits.get`.
    async fn cpu_limits(&self) -> Result<CpuLimitsState>;
    /// `system.cpuLimits.set`.
    async fn set_cpu_limits(&self, set: &CpuLimitsSet) -> Result<()>;
    /// `system.socBalance.get`.
    async fn soc_balance(&self) -> Result<SocBalanceState>;
    /// `system.socBalance.set`.
    async fn set_soc_balance(&self, balance: u32, offset: u32) -> Result<()>;
    /// `system.gpu.range.get`.
    async fn gpu_range(&self) -> Result<GpuRangeState>;
    /// `system.gpu.range.set`.
    async fn set_gpu_range(&self, min_mhz: u32, max_mhz: u32) -> Result<()>;
    /// `system.fan.get` through `FanMode1`.
    async fn fan(&self) -> Result<FanState>;
    /// `system.fan.set` through `FanMode1`.
    async fn set_fan(&self, mode: &str) -> Result<()>;
    /// `system.chargeBehaviour.get`.
    async fn charge_behaviour(&self) -> Result<ChargeBehaviourState>;
    /// `system.chargeBehaviour.set`.
    async fn set_charge_behaviour(&self, value: &str) -> Result<()>;
    /// `PackagePower1.Sample`.
    async fn package_power(&self) -> Result<PackagePower>;
}

// ---- shared validation (client and fake) -------------------------------------------

fn within(what: &str, v: u32, lo: u32, hi: u32) -> Result<()> {
    if v < lo || v > hi {
        return Err(Error::invalid(format!("{what} {v} outside [{lo}, {hi}]")));
    }
    Ok(())
}

/// Bounds of `state` intersected with hostd's entry.
pub(crate) fn boost_bounds(state: &mut BoostState, table: Option<&DeviceBounds>) {
    if let Some(t) = table {
        state.min = state.min.max(*t.boost_w.start());
        state.max = state.max.min(*t.boost_w.end());
        state.offset_max = state.offset_max.min(t.boost_offset_max_w);
    }
}

/// `SetBoost` arguments `(mode, limit_w, offset_w)` for `set`, or `EINVAL`.
pub(crate) fn boost_args(set: &BoostSet, state: &BoostState) -> Result<(String, u32, u32)> {
    if !state.modes.contains(&set.mode) {
        return Err(Error::invalid(format!(
            "boost mode {:?} not in {:?}",
            set.mode, state.modes
        )));
    }
    match set.mode.as_str() {
        "manual" => {
            if set.offset_w.is_some() {
                return Err(Error::invalid("offsetW only with mode \"follow\""));
            }
            let w = set
                .watts
                .ok_or_else(|| Error::invalid("mode \"manual\" needs watts"))?;
            within("boost", w, state.min, state.max)?;
            Ok((set.mode.clone(), w, 0))
        }
        "follow" => {
            if set.watts.is_some() {
                return Err(Error::invalid("watts only with mode \"manual\""));
            }
            let o = set.offset_w.unwrap_or(0);
            within("boost offset", o, 0, state.offset_max)?;
            Ok((set.mode.clone(), 0, o))
        }
        _ => {
            if set.watts.is_some() || set.offset_w.is_some() {
                return Err(Error::invalid(format!(
                    "mode {:?} takes neither watts nor offsetW",
                    set.mode
                )));
            }
            Ok((set.mode.clone(), 0, 0))
        }
    }
}

pub(crate) fn check_epp(by_type: &BTreeMap<String, String>, state: &EppState) -> Result<()> {
    if by_type.is_empty() {
        return Err(Error::invalid("byType is empty"));
    }
    if by_type.contains_key("all") && by_type.len() > 1 {
        return Err(Error::invalid(
            "\"all\" cannot be combined with per-type keys",
        ));
    }
    for (k, v) in by_type {
        if !state.types.iter().any(|t| t == k) {
            return Err(Error::invalid(format!(
                "core type {k:?} not in {:?}",
                state.types
            )));
        }
        if !state.available.iter().any(|a| a == v) {
            return Err(Error::invalid(format!(
                "energy preference {v:?} not in {:?}",
                state.available
            )));
        }
    }
    Ok(())
}

pub(crate) fn cpu_limits_bounds(state: &mut CpuLimitsState, table: Option<&DeviceBounds>) {
    state.max_perf_pct_min = state
        .max_perf_pct_min
        .max(crate::hw_bounds::hard::MAX_PERF_PCT_MIN);
    if let Some(t) = table {
        state.max_perf_pct_min = state.max_perf_pct_min.max(t.max_perf_pct_min);
    }
}

pub(crate) fn check_cpu_limits(
    set: &CpuLimitsSet,
    state: &CpuLimitsState,
    table: Option<&DeviceBounds>,
) -> Result<()> {
    if set.max_perf_pct.is_none() && set.min_perf_pct.is_none() && set.core_type_max_mhz.is_none() {
        return Err(Error::invalid("cpuLimits.set needs at least one field"));
    }
    let max = set.max_perf_pct.unwrap_or(state.max_perf_pct);
    if let Some(m) = set.max_perf_pct {
        within("maxPerfPct", m, state.max_perf_pct_min, 100)?;
    }
    if let Some(m) = set.min_perf_pct {
        let cap = table.map_or(100, |t| t.min_perf_pct_ac_only_max).min(max);
        within("minPerfPct", m, 0, cap)?;
    }
    if let Some(map) = &set.core_type_max_mhz {
        if map.is_empty() {
            return Err(Error::invalid("coreTypeMaxMhz is empty"));
        }
        for (k, v) in map {
            let [lo, hi] = state.core_type_range.get(k).ok_or_else(|| {
                Error::invalid(format!("core type {k:?} not in the provider's types"))
            })?;
            within(&format!("coreTypeMaxMhz.{k}"), *v, *lo, *hi)?;
        }
    }
    Ok(())
}

pub(crate) fn soc_bounds(state: &mut SocBalanceState, table: Option<&DeviceBounds>) {
    if let Some(t) = table {
        state.balance_min = state.balance_min.max(*t.soc_balance.start());
        state.balance_max = state.balance_max.min(*t.soc_balance.end());
        state.offset_max = state.offset_max.min(*t.soc_offset.end());
    }
}

pub(crate) fn check_soc(balance: u32, offset: u32, state: &SocBalanceState) -> Result<()> {
    within("balance", balance, state.balance_min, state.balance_max)?;
    within("offset", offset, 0, state.offset_max)
}

pub(crate) fn check_gpu_range(min: u32, max: u32, state: &GpuRangeState) -> Result<()> {
    if !(state.floor_mhz <= min && min <= max && max <= state.ceil_mhz) {
        return Err(Error::invalid(format!(
            "GPU range [{min}, {max}] MHz must satisfy {} <= min <= max <= {}",
            state.floor_mhz, state.ceil_mhz
        )));
    }
    Ok(())
}

pub(crate) fn filter_charge_behaviours(
    available: Vec<String>,
    table: Option<&DeviceBounds>,
) -> Vec<String> {
    available
        .into_iter()
        .filter(|b| crate::hw_bounds::hard::CHARGE_BEHAVIOURS.contains(&b.as_str()))
        .filter(|b| table.is_none_or(|t| t.charge_behaviours.contains(&b.as_str())))
        .collect()
}

pub(crate) fn filter_fan_modes(
    available: Vec<String>,
    table: Option<&DeviceBounds>,
) -> Vec<String> {
    available
        .into_iter()
        .filter(|m| table.is_none_or(|t| t.fan_modes.contains(&m.as_str())))
        .collect()
}

/// Map a Hw1 error name and message per the §11.5 table; `None` for other names.
pub fn error_for_name(name: &str, desc: &str) -> Option<Error> {
    let desc = desc.to_string();
    Some(match name {
        "org.freedesktop.DBus.Error.InvalidArgs" => Error::InvalidArgument(desc),
        "org.freedesktop.DBus.Error.AccessDenied" => {
            Error::Busy(format!("session not active: {desc}"))
        }
        "org.freedesktop.DBus.Error.LimitsExceeded" => Error::RateLimited(desc),
        error_name::BUSY => Error::Busy(desc),
        error_name::NOT_APPLIED => Error::Busy(format!("not applied: {desc}")),
        error_name::LOCKED => Error::Busy(format!("locked: {desc}")),
        error_name::NOT_SUPPORTED => Error::Unsupported(desc),
        error_name::DISABLED => Error::Unsupported(format!("provider disabled: {desc}")),
        _ => return None,
    })
}

/// Map a provider's D-Bus error per the §11.5 table (module docs).
pub(crate) fn map_error(e: zbus::Error) -> Error {
    let (name, desc) = match &e {
        zbus::Error::MethodError(name, desc, _) => {
            (name.as_str().to_string(), desc.clone().unwrap_or_default())
        }
        zbus::Error::FDO(fdo) => match fdo.as_ref() {
            zbus::fdo::Error::ZBus(zbus::Error::MethodError(name, desc, _)) => {
                (name.as_str().to_string(), desc.clone().unwrap_or_default())
            }
            other => {
                use zbus::DBusError;
                (
                    other.name().as_str().to_string(),
                    other.description().unwrap_or_default().to_string(),
                )
            }
        },
        _ => return Error::from(e),
    };
    error_for_name(&name, &desc).unwrap_or_else(|| Error::from(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_rules() {
        assert!(identity_problems(
            Some(1),
            Some("oxp3-hw"),
            Some("1.0.0"),
            Some("onexplayer-3")
        )
        .is_empty());
        assert_eq!(
            identity_problems(
                Some(2),
                Some("oxp3-hw"),
                Some("1.0.0"),
                Some("onexplayer-3")
            )
            .len(),
            1
        );
        assert_eq!(
            identity_problems(Some(1), Some("OXP3"), Some("1.0"), Some("steam-deck")).len(),
            3
        );
        assert!(!identity_problems(None, None, None, None).is_empty());
        for ok in [
            "1.0.0",
            "0.1.0-rc.1",
            "1.2.3+git.abc",
            "10.20.30-alpha-1+b.2",
        ] {
            assert!(is_semver(ok), "{ok}");
        }
        for bad in [
            "1.0",
            "01.0.0",
            "1.0.0-",
            "1.0.0+",
            "1.0.0-a..b",
            "v1.0.0",
            "",
        ] {
            assert!(!is_semver(bad), "{bad}");
        }
    }

    #[test]
    fn provider_state() {
        let mut p = Hw1Probe {
            present: true,
            provider_name: Some("oxp3-hw".into()),
            provider_version: Some("1.0.0".into()),
            ..Default::default()
        };
        assert_eq!(p.state(|_, _| false), Some(ProviderState::Ok));
        assert_eq!(
            p.state(|n, v| n == "oxp3-hw" && v == "1.0.0"),
            Some(ProviderState::Revoked)
        );
        p.unavailable.insert("fan".into(), "kernel".into());
        p.unavailable.insert("boost".into(), "grants".into());
        assert_eq!(p.state(|_, _| false), Some(ProviderState::GrantsMissing));
        p.unavailable = [("boost", "disabled"), ("fan", "disabled")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into();
        assert_eq!(p.state(|_, _| false), Some(ProviderState::Disabled));
        p.problems.push("x".into());
        assert_eq!(p.state(|_, _| false), Some(ProviderState::Unrecognised));
        assert_eq!(Hw1Probe::default().state(|_, _| false), None);
        assert_eq!(
            serde_json::to_value(ProviderState::GrantsMissing).unwrap(),
            serde_json::json!("grants-missing")
        );
    }

    #[test]
    fn boost_rules() {
        let st = BoostState {
            mode: "firmware".into(),
            modes: vec!["firmware".into(), "follow".into(), "manual".into()],
            watts: 52,
            offset_w: 0,
            min: 5,
            max: 52,
            offset_max: 47,
            effective: 52,
        };
        let set = |m: &str, w: Option<u32>, o: Option<u32>| BoostSet {
            mode: m.into(),
            watts: w,
            offset_w: o,
        };
        assert_eq!(
            boost_args(&set("manual", Some(40), None), &st).unwrap(),
            ("manual".into(), 40, 0)
        );
        assert_eq!(
            boost_args(&set("follow", None, Some(10)), &st).unwrap(),
            ("follow".into(), 0, 10)
        );
        assert_eq!(
            boost_args(&set("firmware", None, None), &st).unwrap(),
            ("firmware".into(), 0, 0)
        );
        for bad in [
            set("manual", Some(53), None),
            set("manual", Some(4), None),
            set("manual", None, None),
            set("manual", Some(40), Some(1)),
            set("follow", Some(40), None),
            set("follow", None, Some(48)),
            set("firmware", Some(52), None),
            set("turbo", None, None),
        ] {
            assert_eq!(
                boost_args(&bad, &st).unwrap_err().code(),
                "EINVAL",
                "{bad:?}"
            );
        }
        let mut narrow = st.clone();
        let mut t = crate::hw_bounds::ONEXPLAYER_3.clone();
        t.boost_w = 10..=40;
        t.boost_offset_max_w = 5;
        boost_bounds(&mut narrow, Some(&t));
        assert_eq!((narrow.min, narrow.max, narrow.offset_max), (10, 40, 5));
    }

    #[test]
    fn epp_cpu_soc_gpu_rules() {
        let st = EppState {
            by_type: BTreeMap::new(),
            types: vec!["all".into(), "p".into(), "e".into()],
            available: vec!["performance".into(), "power".into()],
        };
        let m = |kv: &[(&str, &str)]| -> BTreeMap<String, String> {
            kv.iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect()
        };
        assert!(check_epp(&m(&[("all", "power")]), &st).is_ok());
        assert!(check_epp(&m(&[("p", "performance"), ("e", "power")]), &st).is_ok());
        for bad in [
            m(&[]),
            m(&[("all", "power"), ("p", "power")]),
            m(&[("lpe", "power")]),
            m(&[("p", "fast")]),
        ] {
            assert_eq!(check_epp(&bad, &st).unwrap_err().code(), "EINVAL");
        }
        let cl = CpuLimitsState {
            max_perf_pct: 100,
            min_perf_pct: 9,
            max_perf_pct_min: 30,
            core_type_max_mhz: BTreeMap::new(),
            core_type_range: [("p".to_string(), [400, 5100])].into(),
        };
        let t = Some(&crate::hw_bounds::ONEXPLAYER_3);
        let ok = CpuLimitsSet {
            max_perf_pct: Some(60),
            min_perf_pct: Some(50),
            core_type_max_mhz: Some([("p".to_string(), 3000)].into()),
        };
        assert!(check_cpu_limits(&ok, &cl, t).is_ok());
        for bad in [
            CpuLimitsSet::default(),
            CpuLimitsSet {
                max_perf_pct: Some(29),
                ..Default::default()
            },
            CpuLimitsSet {
                max_perf_pct: Some(101),
                ..Default::default()
            },
            CpuLimitsSet {
                min_perf_pct: Some(51),
                ..Default::default()
            },
            CpuLimitsSet {
                max_perf_pct: Some(40),
                min_perf_pct: Some(41),
                ..Default::default()
            },
            CpuLimitsSet {
                core_type_max_mhz: Some([("e".to_string(), 3000)].into()),
                ..Default::default()
            },
            CpuLimitsSet {
                core_type_max_mhz: Some([("p".to_string(), 6000)].into()),
                ..Default::default()
            },
            CpuLimitsSet {
                core_type_max_mhz: Some(BTreeMap::new()),
                ..Default::default()
            },
        ] {
            assert_eq!(
                check_cpu_limits(&bad, &cl, t).unwrap_err().code(),
                "EINVAL",
                "{bad:?}"
            );
        }
        let mut soc = SocBalanceState {
            balance: 3,
            offset: 0,
            balance_min: 1,
            balance_max: 6,
            offset_max: 6,
            active: true,
        };
        soc_bounds(&mut soc, t);
        assert_eq!((soc.balance_max, soc.offset_max), (5, 3));
        assert!(check_soc(5, 3, &soc).is_ok());
        assert!(check_soc(6, 0, &soc).is_err());
        assert!(check_soc(0, 0, &soc).is_err());
        assert!(check_soc(3, 4, &soc).is_err());
        let g = GpuRangeState {
            min_mhz: 100,
            max_mhz: 2300,
            floor_mhz: 100,
            ceil_mhz: 2300,
        };
        assert!(check_gpu_range(100, 2300, &g).is_ok());
        assert!(check_gpu_range(800, 800, &g).is_ok());
        assert!(check_gpu_range(99, 2300, &g).is_err());
        assert!(check_gpu_range(900, 800, &g).is_err());
        assert!(check_gpu_range(100, 2301, &g).is_err());
        assert_eq!(
            filter_charge_behaviours(
                [
                    "auto",
                    "inhibit-charge",
                    "inhibit-charge-awake",
                    "force-discharge"
                ]
                .map(String::from)
                .to_vec(),
                t
            ),
            vec!["auto".to_string(), "inhibit-charge-awake".to_string()]
        );
    }

    #[test]
    fn package_watts_round_to_a_tenth() {
        assert_eq!(
            PackagePower {
                milliwatts: 4200,
                window_ms: 1000
            }
            .watts(),
            4.2
        );
        assert_eq!(
            PackagePower {
                milliwatts: 12_300,
                window_ms: 1500
            }
            .watts(),
            12.3
        );
    }
}
