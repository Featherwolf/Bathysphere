// SPDX-License-Identifier: MIT
//! Params and results of the Phase H broker methods (§5.3, §11): the static rules only. Ranges
//! that come from the backend, hostd's device table, leases, confirms and the open-surface rule
//! are hostd's (all `EINVAL`, `EBUSY` or `EPERM` at call time, never clamped).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{limits, Encoding, Validate};
use crate::hardware::Knob;
use crate::rpc::{AppId, ErrorCode, RpcError};

fn inval(msg: impl Into<String>) -> RpcError {
    RpcError::invalid(msg)
}

fn is_rule_id(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=48).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

fn name_ok(field: &str, s: &str) -> Result<(), RpcError> {
    if s.is_empty() || s.len() > 64 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b)) {
        return Err(inval(format!("`{field}` must be a backend name (1–64 of [A-Za-z0-9_.-])")));
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// fs.system.*
// ---------------------------------------------------------------------------------------------

/// `fs.system.stat` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SystemPathParams {
    /// One manifest `systemRead` entry, byte for byte (else `EPERM`).
    pub path: String,
}

impl Validate for SystemPathParams {
    fn validate(&self) -> Result<(), RpcError> {
        if !self.path.starts_with('/') || self.path.len() > 256 {
            return Err(inval("`path` is an absolute path of at most 256 bytes"));
        }
        Ok(())
    }
}

/// `fs.system.read` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemReadParams {
    /// One manifest `systemRead` entry.
    pub path: String,
    /// At most this many bytes (≤ 512 KiB).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// `utf8` (default) or `base64`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
}

impl Validate for SystemReadParams {
    fn validate(&self) -> Result<(), RpcError> {
        SystemPathParams { path: self.path.clone() }.validate()?;
        super::in_range("maxBytes", self.max_bytes, 1, limits::HOME_READ_MAX_BYTES)
    }
}

// ---------------------------------------------------------------------------------------------
// system.hardware.*
// ---------------------------------------------------------------------------------------------

/// Provider `state` (§5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ProviderState {
    /// Recognised and serving.
    Ok,
    /// Not on hostd's reviewed list.
    Unrecognised,
    /// Revoked by a hostd release.
    Revoked,
    /// Disabled by the user.
    Disabled,
    /// Its package's sysfs grants are missing.
    GrantsMissing,
}

/// `system.hardware.get.provider`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderInfo {
    /// Provider name.
    pub name: String,
    /// Provider version.
    pub version: String,
    /// The device entry it serves.
    pub device: String,
    /// Hw1 API version.
    pub api: String,
    /// State.
    pub state: ProviderState,
}

/// `owner` of a knob as a plugin sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KnobOwner {
    /// Steam owns it.
    Steam,
    /// This plugin holds the lease.
    #[serde(rename = "self")]
    Myself,
    /// Another plugin or program.
    Other,
    /// Nobody.
    None,
}

/// `lastReadBack`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReadBack {
    /// The last write read back as written.
    Ok,
    /// It did not.
    Mismatch,
}

/// One `system.hardware.get.knobs` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KnobStatus {
    /// Knob.
    pub knob: Knob,
    /// Backend ([`crate::hardware::is_backend`]).
    pub backend: String,
    /// Available now.
    pub available: bool,
    /// Owner.
    pub owner: KnobOwner,
    /// The lease holder's plugin name (leased knobs with a holder).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease: Option<String>,
    /// Someone else wrote it since the plugin did.
    pub overridden: bool,
    /// The last read-back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_read_back: Option<ReadBack>,
    /// Why it is unavailable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// `system.hardware.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareState {
    /// The Hw1 provider, if one is installed.
    pub provider: Option<ProviderInfo>,
    /// Every knob.
    pub knobs: Vec<KnobStatus>,
}

impl Validate for HardwareState {
    fn validate(&self) -> Result<(), RpcError> {
        for k in &self.knobs {
            if !crate::hardware::is_backend(&k.backend) {
                return Err(RpcError::new(ErrorCode::Einternal, format!("bad backend `{}`", k.backend)));
            }
            if k.lease.is_some() && !k.knob.is_leased() {
                return Err(RpcError::new(ErrorCode::Einternal, format!("`{}` is not leased", k.knob)));
            }
        }
        Ok(())
    }
}

/// `system.hardware.release` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareReleaseParams {
    /// Leased knob ids (default: all).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub knobs: Option<Vec<Knob>>,
}

impl Validate for HardwareReleaseParams {
    fn validate(&self) -> Result<(), RpcError> {
        if let Some(k) = self.knobs.iter().flatten().find(|k| !k.is_leased()) {
            return Err(inval(format!("`{k}` is not a leased knob")));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Knob get/set shapes
// ---------------------------------------------------------------------------------------------

/// `capped` of `system.tdp.get`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Capped {
    /// Held above the battery maximum while on battery (§11.4).
    Battery,
}

/// `system.gpu.range.get` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GpuRange {
    /// Lowest clock of the range.
    pub min_mhz: u32,
    /// Highest clock of the range.
    pub max_mhz: u32,
    /// The lowest allowed `minMhz`.
    pub floor_mhz: u32,
    /// The highest allowed `maxMhz`.
    pub ceil_mhz: u32,
}

/// `system.gpu.range.set` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GpuRangeSetParams {
    /// Lowest clock.
    pub min_mhz: u32,
    /// Highest clock.
    pub max_mhz: u32,
}

impl Validate for GpuRangeSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        if self.min_mhz > self.max_mhz {
            return Err(inval("`minMhz` ≤ `maxMhz`"));
        }
        Ok(())
    }
}

/// `system.cpuGovernor.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Governor {
    /// Current governor.
    pub governor: String,
    /// The backend's governors.
    pub available: Vec<String>,
}

/// `system.cpuGovernor.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GovernorSetParams {
    /// A governor from `available`.
    pub governor: String,
}

impl Validate for GovernorSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        name_ok("governor", &self.governor)
    }
}

/// `system.energy.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Energy {
    /// Active profile.
    pub profile: String,
    /// The daemon's profiles.
    pub available: Vec<String>,
    /// The plugin holds one.
    pub held: bool,
    /// `PerformanceDegraded` when not empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub degraded: Option<String>,
}

/// `system.energy.set`, `system.gpu.powerProfile.set` params use [`super::ProfileSetParams`].
pub type EnergySetParams = super::ProfileSetParams;

/// `system.boost` modes hostd knows the rules of.
pub const BOOST_MANUAL: &str = "manual";
/// The mode that follows the sustained limit with an offset.
pub const BOOST_FOLLOW: &str = "follow";

/// `system.boost.get` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Boost {
    /// Mode.
    pub mode: String,
    /// The provider's modes.
    pub modes: Vec<String>,
    /// Manual PL2, W.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub watts: f64,
    /// Offset over the sustained limit in `follow`, W.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub offset_w: f64,
    /// Lowest `watts`.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub min: f64,
    /// Highest `watts`.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub max: f64,
    /// Highest `offsetW`.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub offset_max: f64,
    /// The PL2 the provider holds now, W.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub effective: f64,
}

/// `system.boost.set` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BoostSetParams {
    /// A mode from `modes`.
    pub mode: String,
    /// Only with `manual`.
    #[serde(default, skip_serializing_if = "Option::is_none", serialize_with = "crate::strict::ser_opt_f64")]
    pub watts: Option<f64>,
    /// Only with `follow`.
    #[serde(default, skip_serializing_if = "Option::is_none", serialize_with = "crate::strict::ser_opt_f64")]
    pub offset_w: Option<f64>,
}

impl Validate for BoostSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        name_ok("mode", &self.mode)?;
        if self.watts.is_some() && self.mode != BOOST_MANUAL {
            return Err(inval("`watts` only with mode `manual`"));
        }
        if self.offset_w.is_some() && self.mode != BOOST_FOLLOW {
            return Err(inval("`offsetW` only with mode `follow`"));
        }
        if self.watts.is_some_and(|w| !(w > 0.0 && w.is_finite())) || self.offset_w.is_some_and(|w| !(w >= 0.0 && w.is_finite())) {
            return Err(inval("`watts` > 0 and `offsetW` ≥ 0"));
        }
        Ok(())
    }
}

/// `system.epp.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Epp {
    /// Preference per core type.
    pub by_type: BTreeMap<String, String>,
    /// The provider's core types.
    pub types: Vec<String>,
    /// The preferences.
    pub available: Vec<String>,
}

/// `system.epp.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EppSetParams {
    /// Keys from `types`, values from `available`.
    pub by_type: BTreeMap<String, String>,
}

impl Validate for EppSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        if self.by_type.is_empty() {
            return Err(inval("`byType` has at least one core type"));
        }
        for (k, v) in &self.by_type {
            name_ok("byType key", k)?;
            name_ok("byType value", v)?;
        }
        Ok(())
    }
}

/// `system.cpuLimits.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CpuLimits {
    /// `max_perf_pct`.
    pub max_perf_pct: u32,
    /// `min_perf_pct`.
    pub min_perf_pct: u32,
    /// Lowest allowed `maxPerfPct` (≥ 30).
    pub max_perf_pct_min: u32,
    /// Max clock per core type.
    pub core_type_max_mhz: BTreeMap<String, u32>,
    /// `[min, max]` per core type.
    pub core_type_range: BTreeMap<String, [u32; 2]>,
}

/// `system.cpuLimits.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CpuLimitsSetParams {
    /// In `[maxPerfPctMin, 100]`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_perf_pct: Option<u32>,
    /// Only on AC; at most min(50, `maxPerfPct`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_perf_pct: Option<u32>,
    /// Keys from the provider's core types.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_type_max_mhz: Option<BTreeMap<String, u32>>,
}

impl Validate for CpuLimitsSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        if self.max_perf_pct.is_none() && self.min_perf_pct.is_none() && self.core_type_max_mhz.is_none() {
            return Err(inval("at least one field"));
        }
        super::in_range("maxPerfPct", self.max_perf_pct, crate::hardware::hard_limits::MIN_MAX_PERF_PCT, 100)?;
        let cap = self.max_perf_pct.unwrap_or(100).min(50);
        super::in_range("minPerfPct", self.min_perf_pct, 0, cap)?;
        if let Some(m) = &self.core_type_max_mhz {
            if m.is_empty() {
                return Err(inval("`coreTypeMaxMhz` has at least one core type"));
            }
            for k in m.keys() {
                name_ok("coreTypeMaxMhz key", k)?;
            }
        }
        Ok(())
    }
}

/// `system.socBalance.get` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SocBalance {
    /// Balance.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub balance: f64,
    /// Offset.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub offset: f64,
    /// Lowest balance.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub balance_min: f64,
    /// Highest balance.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub balance_max: f64,
    /// Highest offset.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub offset_max: f64,
    /// False while the platform profile is not `balanced`.
    pub active: bool,
}

/// `system.socBalance.set` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SocBalanceSetParams {
    /// In `[balanceMin, balanceMax]`.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub balance: f64,
    /// In `[0, offsetMax]`.
    #[serde(serialize_with = "crate::strict::ser_f64")]
    pub offset: f64,
}

impl Validate for SocBalanceSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        if !self.balance.is_finite() || !(self.offset.is_finite() && self.offset >= 0.0) {
            return Err(inval("`balance` is a number and `offset` ≥ 0"));
        }
        Ok(())
    }
}

/// `system.chargeBehaviour` values a plugin may set.
pub const CHARGE_BEHAVIOURS: [&str; 2] = ["auto", "inhibit-charge-awake"];

/// `system.chargeBehaviour.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChargeBehaviour {
    /// Current value.
    pub value: String,
    /// The provider's values.
    pub available: Vec<String>,
}

/// `system.chargeBehaviour.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChargeBehaviourSetParams {
    /// `auto` or `inhibit-charge-awake`.
    pub value: String,
}

impl Validate for ChargeBehaviourSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        if !CHARGE_BEHAVIOURS.contains(&self.value.as_str()) {
            return Err(inval("`value` is `auto` or `inhibit-charge-awake`"));
        }
        Ok(())
    }
}

/// Fan modes a backend may offer (§5.3): the values of `system.fan.get` `modes`, and the only
/// ones `system.fan.set` (and a `system.profiles` rule's `fan`) accepts.
pub const FAN_MODES: [&str; 5] = ["auto", "quiet", "max", "os", "firmware"];
/// Fan modes `system.fan.get` `mode` may report that are never offered and never accepted:
/// `manual` is a Hw1 provider's read-back of a manual duty that is neither its quiet nor its full
/// duty (another writer's, a stopped fan included; `schemas/hw1.xml` FanMode). It is never in
/// `modes`; `system.fan.set {mode: "manual"}` is `EINVAL`.
pub const FAN_READ_ONLY_MODES: [&str; 1] = ["manual"];
/// `system.fan.get.reverted` values.
pub const FAN_REVERTS: [&str; 5] = ["temperature", "sensor", "sleep", "disconnect", "stop"];

/// `system.fan.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fan {
    /// Current mode.
    pub mode: String,
    /// The backend's modes.
    pub modes: Vec<String>,
    /// Set after a provider revert.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverted: Option<String>,
}

impl Validate for Fan {
    fn validate(&self) -> Result<(), RpcError> {
        if self.reverted.as_deref().is_some_and(|r| !FAN_REVERTS.contains(&r)) {
            return Err(RpcError::new(ErrorCode::Einternal, "bad `reverted`"));
        }
        if !FAN_MODES.contains(&self.mode.as_str()) && !FAN_READ_ONLY_MODES.contains(&self.mode.as_str()) {
            return Err(RpcError::new(ErrorCode::Einternal, format!("unknown fan mode `{}`", self.mode)));
        }
        if let Some(m) = self.modes.iter().find(|m| !FAN_MODES.contains(&m.as_str())) {
            return Err(RpcError::new(ErrorCode::Einternal, format!("`modes` holds `{m}`, which is not a settable mode")));
        }
        Ok(())
    }
}

/// `system.fan.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FanSetParams {
    /// A mode from `modes`.
    pub mode: String,
}

impl Validate for FanSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        if !FAN_MODES.contains(&self.mode.as_str()) {
            return Err(inval("`mode` is `auto`, `quiet`, `max`, `os` or `firmware`"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// system.profiles.*
// ---------------------------------------------------------------------------------------------

/// `system.profiles` power condition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PowerSource {
    /// On AC.
    Ac,
    /// On battery.
    Battery,
}

/// A rule's condition.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuleWhen {
    /// While this app runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<AppId>,
    /// On this power source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub power: Option<PowerSource>,
    /// Below this battery percentage (5..50).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery_below: Option<u32>,
}

/// What a rule sets (each shaped as its set method's params; `epp` as the `byType` map).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuleSet {
    /// `system.boost.set` params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boost: Option<BoostSetParams>,
    /// An energy profile.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub energy: Option<String>,
    /// EPP per core type.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epp: Option<BTreeMap<String, String>>,
    /// `system.cpuLimits.set` params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_limits: Option<CpuLimitsSetParams>,
    /// `system.socBalance.set` params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soc_balance: Option<SocBalanceSetParams>,
    /// `system.gpu.range.set` params.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_range: Option<GpuRangeSetParams>,
    /// A fan mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan: Option<String>,
    /// A charge behaviour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub charge_behaviour: Option<String>,
}

impl RuleSet {
    /// The knobs the rule sets (each needs its knob's permission, `EPERM`).
    pub fn knobs(&self) -> Vec<Knob> {
        let mut out = Vec::new();
        let mut add = |on: bool, k: Knob| {
            if on {
                out.push(k)
            }
        };
        add(self.boost.is_some(), Knob::Boost);
        add(self.energy.is_some(), Knob::Energy);
        add(self.epp.is_some(), Knob::Epp);
        add(self.cpu_limits.is_some(), Knob::CpuLimits);
        add(self.soc_balance.is_some(), Knob::SocBalance);
        add(self.gpu_range.is_some(), Knob::GpuRange);
        add(self.fan.is_some(), Knob::Fan);
        add(self.charge_behaviour.is_some(), Knob::ChargeBehaviour);
        out
    }

    fn validate(&self) -> Result<(), RpcError> {
        if self.knobs().is_empty() {
            return Err(inval("`set` sets at least one knob"));
        }
        if let Some(b) = &self.boost {
            b.validate()?;
        }
        if let Some(e) = &self.energy {
            name_ok("energy", e)?;
        }
        if let Some(e) = &self.epp {
            EppSetParams { by_type: e.clone() }.validate()?;
        }
        if let Some(c) = &self.cpu_limits {
            c.validate()?;
        }
        if let Some(s) = &self.soc_balance {
            s.validate()?;
        }
        if let Some(g) = &self.gpu_range {
            g.validate()?;
        }
        if let Some(f) = &self.fan {
            FanSetParams { mode: f.clone() }.validate()?;
        }
        if let Some(c) = &self.charge_behaviour {
            ChargeBehaviourSetParams { value: c.clone() }.validate()?;
        }
        Ok(())
    }
}

/// One `system.profiles` rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareRule {
    /// `^[a-z0-9][a-z0-9-]{0,47}$`, unique.
    pub id: String,
    /// Condition (no two rules share one).
    pub when: RuleWhen,
    /// Values.
    pub set: RuleSet,
}

/// At most this many rules.
pub const MAX_RULES: usize = 64;
/// The rules are at most 64 KiB as compact JSON (`EQUOTA`).
pub const MAX_RULES_BYTES: usize = 64 * 1024;

/// `system.profiles.set` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfilesSetParams {
    /// 0–64 rules.
    pub rules: Vec<HardwareRule>,
}

impl Validate for ProfilesSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        if self.rules.len() > MAX_RULES {
            return Err(inval("at most 64 rules"));
        }
        let size = serde_json::to_vec(&self.rules).map(|b| b.len()).unwrap_or(usize::MAX);
        if size > MAX_RULES_BYTES {
            return Err(RpcError::new(ErrorCode::Equota, "rules are at most 64 KiB"));
        }
        let mut ids = BTreeSet::new();
        let mut whens = BTreeSet::new();
        for (i, r) in self.rules.iter().enumerate() {
            if !is_rule_id(&r.id) || !ids.insert(r.id.as_str()) {
                return Err(inval(format!("rules[{i}].id must be a unique `^[a-z0-9][a-z0-9-]{{0,47}}$`")));
            }
            super::in_range("batteryBelow", r.when.battery_below, 5, 50)?;
            if !whens.insert(&r.when) {
                return Err(inval(format!("rules[{i}].when is the same as another rule's")));
            }
            r.set.validate().map_err(|e| inval(format!("rules[{i}].set: {}", e.message)))?;
        }
        Ok(())
    }
}

/// A refusal at apply time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuleFailure {
    /// Knob.
    pub knob: Knob,
    /// Error code.
    pub code: ErrorCode,
    /// Message.
    pub message: String,
}

/// `system.profiles.get.active`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActiveRule {
    /// The rule that won last (`null` when none).
    pub rule: Option<String>,
    /// Refusals at apply time.
    pub failed: Vec<RuleFailure>,
}

/// `system.profiles.get` result.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profiles {
    /// The stored rules.
    pub rules: Vec<HardwareRule>,
    /// What applies now.
    pub active: ActiveRule,
}
