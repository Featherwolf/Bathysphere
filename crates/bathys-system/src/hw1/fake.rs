// SPDX-License-Identifier: GPL-2.0-or-later
//! In-memory Hw1 provider ([`FakeHw1`]) with the contract's lease, default and error rules,
//! shaped like the ONEXPLAYER 3. It implements [`Hw1Control`] for hostd's tests (as the
//! single caller `hostd`) and backs the D-Bus fake in [`crate::bus_fakes::hw1`], where the
//! caller is the sender's unique name.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;

use super::{
    boost_args, check_cpu_limits, check_epp, check_gpu_range, check_soc, error_for_name,
    error_name, BoostSet, BoostState, Change, ChargeBehaviourState, CpuLimitsSet, CpuLimitsState,
    EppState, FanState, GpuRangeState, Hw1Control, Hw1Probe, KnobDescription, PackagePower,
    SocBalanceState, KNOBS, LEASED_KNOBS,
};
use crate::error::{Error, Result};
use crate::hw_bounds::ONEXPLAYER_3;

/// A Hw1 error as a provider sends it: the D-Bus error name and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    /// D-Bus error name.
    pub name: &'static str,
    /// Message.
    pub message: String,
}

impl Fault {
    fn new(name: &'static str, message: impl Into<String>) -> Self {
        Fault {
            name,
            message: message.into(),
        }
    }
    /// `org.freedesktop.DBus.Error.InvalidArgs`.
    pub fn invalid(m: impl Into<String>) -> Self {
        Self::new("org.freedesktop.DBus.Error.InvalidArgs", m)
    }
    fn busy(m: impl Into<String>) -> Self {
        Self::new(error_name::BUSY, m)
    }
    /// The crate error hostd sees for this fault.
    pub fn to_error(&self) -> Error {
        error_for_name(self.name, &self.message)
            .unwrap_or_else(|| Error::DBus(self.message.clone()))
    }
}

impl From<Error> for Fault {
    fn from(e: Error) -> Self {
        match e {
            Error::InvalidArgument(m) => Fault::invalid(m),
            other => Fault::new("org.freedesktop.DBus.Error.Failed", other.to_string()),
        }
    }
}

/// Result of a fake provider operation.
pub type FaultResult<T> = std::result::Result<T, Fault>;

#[derive(Debug, Clone)]
struct State {
    api_version: u32,
    name: String,
    version: String,
    device: String,
    /// Steam's PL1 (W), for `follow`.
    tdp: u32,
    boost_mode: String,
    boost_limit: u32,
    boost_offset: u32,
    epp: BTreeMap<String, String>,
    epp_default: BTreeMap<String, String>,
    max_perf: u32,
    min_perf: u32,
    min_perf_snapshot: u32,
    max_perf_snapshot: u32,
    core_max: BTreeMap<String, u32>,
    core_range: BTreeMap<String, [u32; 2]>,
    on_ac: bool,
    soc: (u32, u32),
    soc_default: (u32, u32),
    soc_active: bool,
    gpu_range: (u32, u32),
    gpu_bounds: (u32, u32),
    fan: String,
    last_revert: String,
    charge: String,
    sample: PackagePower,
    leases: BTreeMap<String, String>,
    overridden: BTreeSet<String>,
    unavailable: BTreeMap<String, String>,
    busy: BTreeMap<String, String>,
    dropped: BTreeSet<String>,
    authorized: bool,
    changes: Vec<Change>,
    writes: Vec<String>,
}

impl State {
    fn oxp3() -> Self {
        let types = ["p", "e", "lpe"];
        let epp: BTreeMap<String, String> = types
            .iter()
            .map(|t| (t.to_string(), "balance_performance".to_string()))
            .collect();
        State {
            api_version: 1,
            name: "fake-hw".into(),
            version: "1.0.0".into(),
            device: ONEXPLAYER_3.id.into(),
            tdp: 25,
            boost_mode: "firmware".into(),
            boost_limit: ONEXPLAYER_3.boost_default_w,
            boost_offset: 0,
            epp_default: epp.clone(),
            epp,
            max_perf: 100,
            min_perf: 9,
            min_perf_snapshot: 9,
            max_perf_snapshot: 100,
            core_max: [("p", 5100), ("e", 3800), ("lpe", 2500)]
                .map(|(k, v)| (k.to_string(), v))
                .into(),
            core_range: [("p", [400, 5100]), ("e", [400, 3800]), ("lpe", [400, 2500])]
                .map(|(k, v)| (k.to_string(), v))
                .into(),
            on_ac: false,
            soc: (3, 0),
            soc_default: (3, 0),
            soc_active: true,
            gpu_range: (100, 2300),
            gpu_bounds: (100, 2300),
            fan: "auto".into(),
            last_revert: String::new(),
            charge: "auto".into(),
            sample: PackagePower {
                milliwatts: 4200,
                window_ms: 1000,
            },
            leases: BTreeMap::new(),
            overridden: BTreeSet::new(),
            unavailable: BTreeMap::new(),
            busy: BTreeMap::new(),
            dropped: BTreeSet::new(),
            authorized: true,
            changes: Vec::new(),
            writes: Vec::new(),
        }
    }

    fn effective_boost(&self) -> u32 {
        let max = ONEXPLAYER_3.boost_w.end();
        match self.boost_mode.as_str() {
            "follow" => (self.tdp + self.boost_offset).min(*max),
            "manual" => self.boost_limit.max(self.tdp),
            _ => ONEXPLAYER_3.boost_default_w.max(self.tdp),
        }
    }

    fn change(&mut self, knob: &str, reason: &str) {
        self.changes.push(Change {
            knob: knob.into(),
            reason: reason.into(),
        });
    }

    /// Authorization, availability and co-writer checks for a setter on `knob`.
    fn gate(&self, knob: &str) -> FaultResult<()> {
        if !self.authorized {
            return Err(Fault::new(
                "org.freedesktop.DBus.Error.AccessDenied",
                "the caller is not the user of seat0's active session",
            ));
        }
        if let Some(reason) = self.unavailable.get(knob) {
            return Err(if reason == "disabled" {
                Fault::new(error_name::DISABLED, "disabled")
            } else {
                Fault::new(error_name::NOT_SUPPORTED, reason.clone())
            });
        }
        if let Some(b) = self.busy.get(knob) {
            return Err(Fault::busy(b.clone()));
        }
        Ok(())
    }

    /// Take or refresh `caller`'s lease on `knob`, or end it when `is_default`.
    fn lease(&mut self, knob: &str, caller: &str, is_default: bool) -> FaultResult<()> {
        if let Some(holder) = self.leases.get(knob) {
            if holder != caller {
                return Err(Fault::busy(format!("lease:{holder}")));
            }
        }
        if is_default {
            self.leases.remove(knob);
        } else {
            self.leases.insert(knob.into(), caller.into());
        }
        self.overridden.remove(knob);
        Ok(())
    }

    fn check_lease(&self, knob: &str, caller: &str) -> FaultResult<()> {
        match self.leases.get(knob) {
            Some(holder) if holder != caller => Err(Fault::busy(format!("lease:{holder}"))),
            _ => Ok(()),
        }
    }

    fn write(&mut self, knob: &str, what: String) -> FaultResult<()> {
        self.writes.push(what);
        if self.dropped.contains(knob) {
            return Err(Fault::new(
                error_name::NOT_APPLIED,
                format!("{knob}=unchanged"),
            ));
        }
        Ok(())
    }

    fn restore_default(&mut self, knob: &str) {
        match knob {
            "boost" => {
                self.boost_mode = "firmware".into();
                self.boost_limit = ONEXPLAYER_3.boost_default_w;
                self.boost_offset = 0;
            }
            "epp" => self.epp = self.epp_default.clone(),
            "cpuLimits" => {
                self.max_perf = self.max_perf_snapshot;
                self.min_perf = self.min_perf_snapshot;
                for (k, [_, hi]) in &self.core_range {
                    self.core_max.insert(k.clone(), *hi);
                }
            }
            "socBalance" => self.soc = self.soc_default,
            "gpuRange" => self.gpu_range = self.gpu_bounds,
            "fan" => self.fan = "auto".into(),
            "chargeBehaviour" => self.charge = "auto".into(),
            _ => {}
        }
    }
}

/// In-memory Hw1 provider (module docs). Clones share state.
#[derive(Debug, Clone)]
pub struct FakeHw1 {
    state: Arc<Mutex<State>>,
}

impl Default for FakeHw1 {
    fn default() -> Self {
        Self::oxp3()
    }
}

/// The caller id the [`Hw1Control`] impl uses.
pub const HOSTD_CALLER: &str = "hostd";

impl FakeHw1 {
    /// A provider for the ONEXPLAYER 3 with every knob available.
    pub fn oxp3() -> Self {
        FakeHw1 {
            state: Arc::new(Mutex::new(State::oxp3())),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Change the identity it reports (`ApiVersion`, `ProviderName`, `ProviderVersion`, `DeviceId`).
    pub fn with_identity(self, api: u32, name: &str, version: &str, device: &str) -> Self {
        {
            let mut s = self.lock();
            s.api_version = api;
            s.name = name.into();
            s.version = version.into();
            s.device = device.into();
        }
        self
    }

    /// Make `knob` unavailable with this `Describe` reason (`kernel`, `grants`, `disabled`, ...).
    pub fn set_unavailable(&self, knob: &str, reason: Option<&str>) {
        let mut s = self.lock();
        match reason {
            Some(r) => {
                s.unavailable.insert(knob.into(), r.into());
                s.change(knob, "unavailable");
            }
            None => {
                if s.unavailable.remove(knob).is_some() {
                    s.change(knob, "available");
                }
            }
        }
    }

    /// Setters of `knob` answer `Busy(message)` (a co-writer runs).
    pub fn set_busy(&self, knob: &str, message: Option<&str>) {
        let mut s = self.lock();
        match message {
            Some(m) => s.busy.insert(knob.into(), m.into()),
            None => s.busy.remove(knob),
        };
    }

    /// Writes to `knob` do not read back (`NotApplied`).
    pub fn drop_writes(&self, knob: &str, drop: bool) {
        let mut s = self.lock();
        if drop {
            s.dropped.insert(knob.into());
        } else {
            s.dropped.remove(knob);
        }
    }

    /// The seat0 check passes (`true`) or fails with `AccessDenied`.
    pub fn set_authorized(&self, yes: bool) {
        self.lock().authorized = yes;
    }

    /// The power source (for `minPerfPct`).
    pub fn set_ac(&self, on_ac: bool) {
        let mut s = self.lock();
        s.on_ac = on_ac;
        if !on_ac && s.min_perf > s.min_perf_snapshot {
            s.min_perf = s.min_perf_snapshot;
            s.change("cpuLimits", "capped-battery");
        }
    }

    /// Steam set a new PL1 through the remote (W).
    pub fn set_tdp(&self, watts: u32) {
        let mut s = self.lock();
        let before = s.effective_boost();
        s.tdp = watts;
        if s.effective_boost() != before {
            s.change("boost", "set");
        }
    }

    /// Another writer changed `knob` twice: mark it overridden.
    pub fn override_knob(&self, knob: &str) {
        let mut s = self.lock();
        s.overridden.insert(knob.into());
        s.change(knob, "overridden");
    }

    /// A safety revert of the fan (`temperature`, `sensor`, `sleep`, `disconnect`, `stop`).
    pub fn revert_fan(&self, why: &str) {
        let mut s = self.lock();
        s.fan = "auto".into();
        s.leases.remove("fan");
        s.last_revert = why.into();
        s.change("fan", &format!("reverted-{why}"));
    }

    /// The connection `caller` went away: its leases end and their knobs return to defaults.
    pub fn disconnect(&self, caller: &str) {
        let mut s = self.lock();
        let held: Vec<String> = s
            .leases
            .iter()
            .filter(|(_, h)| h.as_str() == caller)
            .map(|(k, _)| k.clone())
            .collect();
        for k in held {
            s.leases.remove(&k);
            if !s.overridden.contains(&k) {
                s.restore_default(&k);
            }
            if k == "fan" {
                s.last_revert = "disconnect".into();
            }
            s.change(&k, "reverted-disconnect");
        }
    }

    /// Change notices so far (what the D-Bus fake emits as `Changed`).
    pub fn changes(&self) -> Vec<Change> {
        self.lock().changes.clone()
    }

    /// Drain the change notices.
    pub fn take_changes(&self) -> Vec<Change> {
        std::mem::take(&mut self.lock().changes)
    }

    /// Accepted writes so far, as `knob=value` strings.
    pub fn writes(&self) -> Vec<String> {
        self.lock().writes.clone()
    }

    /// The holder of `knob`'s lease.
    pub fn lease_holder(&self, knob: &str) -> Option<String> {
        self.lock().leases.get(knob).cloned()
    }

    // ---- the provider operations (caller = unique bus name on D-Bus) --------------------

    /// Identity: `(ApiVersion, ProviderName, ProviderVersion, DeviceId)`.
    pub fn identity(&self) -> (u32, String, String, String) {
        let s = self.lock();
        (
            s.api_version,
            s.name.clone(),
            s.version.clone(),
            s.device.clone(),
        )
    }

    /// `Knobs`.
    pub fn knobs(&self) -> Vec<String> {
        let s = self.lock();
        KNOBS
            .iter()
            .filter(|k| !s.unavailable.contains_key(**k))
            .map(|k| k.to_string())
            .collect()
    }

    /// `Describe(knob)`.
    pub fn describe_knob(&self, knob: &str) -> FaultResult<KnobDescription> {
        if !KNOBS.contains(&knob) {
            return Err(Fault::invalid(format!("unknown knob {knob:?}")));
        }
        let s = self.lock();
        let reason = s.unavailable.get(knob).cloned().unwrap_or_default();
        let leased = LEASED_KNOBS.contains(&knob);
        let mut d = KnobDescription {
            available: reason.is_empty(),
            reason,
            overridden: s.overridden.contains(knob),
            lease: leased.then(|| s.leases.get(knob).cloned().unwrap_or_default()),
            persistence: Some(if knob == "chargeLimit" {
                "persisted".into()
            } else if leased {
                "lease".into()
            } else {
                "volatile".into()
            }),
            source: Some("fake device entry".into()),
            ..Default::default()
        };
        use serde_json::json;
        match knob {
            "tdp" => {
                d.unit = Some("W".into());
                d.min = Some(5);
                d.max = Some(35);
                d.value = Some(json!(s.tdp));
            }
            "boost" => {
                d.unit = Some("W".into());
                d.min = Some(5);
                d.max = Some(52);
                d.values = Some(vec!["firmware".into(), "follow".into(), "manual".into()]);
                d.value = Some(json!(s.boost_mode));
                d.effective = Some(json!(s.effective_boost()));
                d.default = Some(json!("firmware"));
            }
            "epp" => {
                d.unit = Some("enum".into());
                d.value = Some(json!(s.epp));
                d.default = Some(json!(s.epp_default));
            }
            "cpuLimits" => {
                d.unit = Some("percent".into());
                d.min = Some(30);
                d.max = Some(100);
                d.value = Some(json!(s.max_perf));
                d.default = Some(json!(s.max_perf_snapshot));
            }
            "socBalance" => {
                d.unit = Some("level".into());
                d.min = Some(1);
                d.max = Some(5);
                d.value = Some(json!([s.soc.0, s.soc.1]));
                d.default = Some(json!([s.soc_default.0, s.soc_default.1]));
            }
            "gpuRange" => {
                d.unit = Some("MHz".into());
                d.min = Some(s.gpu_bounds.0);
                d.max = Some(s.gpu_bounds.1);
                d.value = Some(json!([s.gpu_range.0, s.gpu_range.1]));
                d.default = Some(json!([s.gpu_bounds.0, s.gpu_bounds.1]));
            }
            "fan" => {
                d.unit = Some("enum".into());
                d.values = Some(vec!["auto".into(), "quiet".into(), "max".into()]);
                d.value = Some(json!(s.fan));
                d.default = Some(json!("auto"));
            }
            "chargeBehaviour" => {
                d.unit = Some("enum".into());
                d.values = Some(vec!["auto".into(), "inhibit-charge-awake".into()]);
                d.value = Some(json!(s.charge));
                d.default = Some(json!("auto"));
            }
            "chargeLimit" => {
                d.unit = Some("percent".into());
                d.min = Some(50);
                d.max = Some(100);
                d.value = Some(json!(100));
            }
            "packagePower" => {
                d.unit = Some("mW".into());
                d.value = Some(json!(s.sample.milliwatts));
            }
            _ => {
                d.unit = Some("enum".into());
            }
        }
        Ok(d)
    }

    /// `Release(knobs)` for `caller`.
    pub fn release_as(&self, caller: &str, knobs: &[String]) -> FaultResult<()> {
        if let Some(bad) = knobs.iter().find(|k| !LEASED_KNOBS.contains(&k.as_str())) {
            return Err(Fault::invalid(format!("{bad:?} is not a leased knob")));
        }
        let mut s = self.lock();
        s.gate("")?;
        let targets: Vec<String> = if knobs.is_empty() {
            s.leases
                .iter()
                .filter(|(_, h)| h.as_str() == caller)
                .map(|(k, _)| k.clone())
                .collect()
        } else {
            knobs.to_vec()
        };
        for k in targets {
            if s.leases.get(&k).map(String::as_str) != Some(caller) {
                continue;
            }
            s.leases.remove(&k);
            if !s.overridden.contains(&k) {
                s.restore_default(&k);
            }
            s.change(&k, "released");
        }
        Ok(())
    }

    /// `TakeControl(knobs)` for `caller`.
    pub fn take_control_as(&self, caller: &str, knobs: &[String]) -> FaultResult<()> {
        if knobs.is_empty() {
            return Err(Fault::invalid("TakeControl needs at least one knob"));
        }
        if let Some(bad) = knobs.iter().find(|k| !KNOBS.contains(&k.as_str())) {
            return Err(Fault::invalid(format!("unknown knob {bad:?}")));
        }
        let mut s = self.lock();
        s.gate("")?;
        for k in knobs {
            s.check_lease(k, caller)?;
        }
        for k in knobs {
            if s.overridden.remove(k.as_str()) {
                s.change(k, "set");
            }
        }
        Ok(())
    }

    /// `PowerLimits1` state.
    pub fn boost_state(&self) -> BoostState {
        let s = self.lock();
        BoostState {
            mode: s.boost_mode.clone(),
            modes: vec!["firmware".into(), "follow".into(), "manual".into()],
            watts: s.boost_limit,
            offset_w: s.boost_offset,
            min: *ONEXPLAYER_3.boost_w.start(),
            max: *ONEXPLAYER_3.boost_w.end(),
            offset_max: ONEXPLAYER_3.boost_offset_max_w,
            effective: s.effective_boost(),
        }
    }

    /// `SetBoost(mode, limit_w, offset_w)` for `caller`.
    pub fn set_boost_as(
        &self,
        caller: &str,
        mode: &str,
        limit_w: u32,
        offset_w: u32,
    ) -> FaultResult<u32> {
        let st = self.boost_state();
        let set = BoostSet {
            mode: mode.into(),
            watts: (limit_w != 0 || mode == "manual").then_some(limit_w),
            offset_w: (offset_w != 0).then_some(offset_w),
        };
        let (mode, limit, offset) = boost_args(&set, &st)?;
        let mut s = self.lock();
        s.gate("boost")?;
        s.check_lease("boost", caller)?;
        s.write("boost", format!("boost={mode}/{limit}/{offset}"))?;
        s.lease("boost", caller, mode == "firmware")?;
        s.boost_mode = mode;
        if limit != 0 {
            s.boost_limit = limit;
        }
        s.boost_offset = offset;
        s.change("boost", "set");
        Ok(s.effective_boost())
    }

    /// `CpuEnergy1` state.
    pub fn epp_state(&self) -> EppState {
        let s = self.lock();
        EppState {
            by_type: s.epp.clone(),
            types: ["all", "p", "e", "lpe"].map(String::from).to_vec(),
            available: [
                "default",
                "performance",
                "balance_performance",
                "balance_power",
                "power",
            ]
            .map(String::from)
            .to_vec(),
        }
    }

    /// `SetEnergyPreference(map)` for `caller`.
    pub fn set_epp_as(&self, caller: &str, map: &BTreeMap<String, String>) -> FaultResult<()> {
        let st = self.epp_state();
        check_epp(map, &st)?;
        let mut s = self.lock();
        s.gate("epp")?;
        s.check_lease("epp", caller)?;
        s.write("epp", format!("epp={map:?}"))?;
        let mut next = s.epp.clone();
        match map.get("all") {
            Some(v) => next.values_mut().for_each(|x| *x = v.clone()),
            None => next.extend(map.clone()),
        }
        let is_default = next == s.epp_default;
        s.lease("epp", caller, is_default)?;
        s.epp = next;
        s.change("epp", "set");
        Ok(())
    }

    /// `CpuLimits1` state.
    pub fn cpu_limits_state(&self) -> CpuLimitsState {
        let s = self.lock();
        CpuLimitsState {
            max_perf_pct: s.max_perf,
            min_perf_pct: s.min_perf,
            max_perf_pct_min: 30,
            core_type_max_mhz: s.core_max.clone(),
            core_type_range: s.core_range.clone(),
        }
    }

    /// `SetCpuLimits` for `caller`.
    pub fn set_cpu_limits_as(&self, caller: &str, set: &CpuLimitsSet) -> FaultResult<()> {
        let st = self.cpu_limits_state();
        check_cpu_limits(set, &st, Some(&ONEXPLAYER_3))?;
        let mut s = self.lock();
        s.gate("cpuLimits")?;
        s.check_lease("cpuLimits", caller)?;
        if let Some(m) = set.min_perf_pct {
            if m > s.min_perf_snapshot && !s.on_ac {
                return Err(Fault::busy("battery"));
            }
        }
        s.write("cpuLimits", format!("cpuLimits={set:?}"))?;
        if let Some(v) = set.max_perf_pct {
            s.max_perf = v;
        }
        if let Some(v) = set.min_perf_pct {
            s.min_perf = v;
        }
        if let Some(m) = &set.core_type_max_mhz {
            s.core_max.extend(m.clone());
        }
        let is_default = s.max_perf == s.max_perf_snapshot
            && s.min_perf == s.min_perf_snapshot
            && s.core_range
                .iter()
                .all(|(k, [_, hi])| s.core_max.get(k) == Some(hi));
        s.lease("cpuLimits", caller, is_default)?;
        s.change("cpuLimits", "set");
        Ok(())
    }

    /// `SocBalance1` state.
    pub fn soc_state(&self) -> SocBalanceState {
        let s = self.lock();
        SocBalanceState {
            balance: s.soc.0,
            offset: s.soc.1,
            balance_min: 1,
            balance_max: 5,
            offset_max: 3,
            active: s.soc_active,
        }
    }

    /// `SetSocBalance` for `caller`.
    pub fn set_soc_as(&self, caller: &str, balance: u32, offset: u32) -> FaultResult<()> {
        check_soc(balance, offset, &self.soc_state())?;
        let mut s = self.lock();
        s.gate("socBalance")?;
        s.check_lease("socBalance", caller)?;
        s.write("socBalance", format!("socBalance={balance}/{offset}"))?;
        let is_default = (balance, offset) == s.soc_default;
        s.lease("socBalance", caller, is_default)?;
        s.soc = (balance, offset);
        s.change("socBalance", "set");
        Ok(())
    }

    /// `GpuRange1` state.
    pub fn gpu_range_state(&self) -> GpuRangeState {
        let s = self.lock();
        GpuRangeState {
            min_mhz: s.gpu_range.0,
            max_mhz: s.gpu_range.1,
            floor_mhz: s.gpu_bounds.0,
            ceil_mhz: s.gpu_bounds.1,
        }
    }

    /// `SetAutoRange` for `caller`.
    pub fn set_gpu_range_as(&self, caller: &str, min: u32, max: u32) -> FaultResult<()> {
        check_gpu_range(min, max, &self.gpu_range_state())?;
        let mut s = self.lock();
        s.gate("gpuRange")?;
        s.check_lease("gpuRange", caller)?;
        s.write("gpuRange", format!("gpuRange={min}/{max}"))?;
        let is_default = (min, max) == s.gpu_bounds;
        s.lease("gpuRange", caller, is_default)?;
        s.gpu_range = (min, max);
        s.change("gpuRange", "set");
        Ok(())
    }

    /// `FanMode1` state (the provider's own words; `last_revert` as `reverted`).
    pub fn fan_state(&self) -> FanState {
        let s = self.lock();
        FanState {
            mode: s.fan.clone(),
            modes: ONEXPLAYER_3
                .fan_modes
                .iter()
                .map(|m| m.to_string())
                .collect(),
            reverted: (!s.last_revert.is_empty()).then(|| s.last_revert.clone()),
        }
    }

    /// `SetFanMode` for `caller`.
    pub fn set_fan_as(&self, caller: &str, mode: &str) -> FaultResult<()> {
        if !ONEXPLAYER_3.fan_modes.contains(&mode) {
            return Err(Fault::invalid(format!("fan mode {mode:?}")));
        }
        let mut s = self.lock();
        s.gate("fan")?;
        s.check_lease("fan", caller)?;
        s.write("fan", format!("fan={mode}"))?;
        s.lease("fan", caller, mode == "auto")?;
        s.fan = mode.into();
        if mode != "auto" {
            s.last_revert.clear();
        }
        s.change("fan", "set");
        Ok(())
    }

    /// `BatteryChargeBehaviour1` state.
    pub fn charge_state(&self) -> ChargeBehaviourState {
        ChargeBehaviourState {
            value: self.lock().charge.clone(),
            available: ONEXPLAYER_3
                .charge_behaviours
                .iter()
                .map(|b| b.to_string())
                .collect(),
        }
    }

    /// `SetChargeBehaviour` for `caller`.
    pub fn set_charge_as(&self, caller: &str, value: &str) -> FaultResult<()> {
        if !ONEXPLAYER_3.charge_behaviours.contains(&value) {
            return Err(Fault::invalid(format!("charge behaviour {value:?}")));
        }
        let mut s = self.lock();
        s.gate("chargeBehaviour")?;
        s.check_lease("chargeBehaviour", caller)?;
        s.write("chargeBehaviour", format!("chargeBehaviour={value}"))?;
        s.lease("chargeBehaviour", caller, value == "auto")?;
        s.charge = value.into();
        s.change("chargeBehaviour", "set");
        Ok(())
    }

    /// `Sample()`.
    pub fn sample(&self) -> FaultResult<PackagePower> {
        let s = self.lock();
        s.gate("packagePower")?;
        Ok(s.sample)
    }

    fn knob_gate(&self, knob: &str) -> Result<()> {
        let s = self.lock();
        match s.unavailable.get(knob) {
            Some(r) if r == "disabled" => Err(Error::unsupported("provider disabled: disabled")),
            Some(r) => Err(Error::unsupported(r.clone())),
            None => Ok(()),
        }
    }
}

fn e<T>(r: FaultResult<T>) -> Result<T> {
    r.map_err(|f| f.to_error())
}

#[async_trait]
impl Hw1Control for FakeHw1 {
    async fn probe(&self) -> Result<Hw1Probe> {
        let (api, name, version, device) = self.identity();
        let s = self.lock();
        Ok(Hw1Probe {
            present: true,
            unique_name: Some(":fake.1".into()),
            api_version: Some(api),
            problems: super::identity_problems(
                Some(api),
                Some(&name),
                Some(&version),
                Some(&device),
            ),
            provider_name: Some(name),
            provider_version: Some(version),
            device_id: Some(device),
            knobs: KNOBS
                .iter()
                .filter(|k| !s.unavailable.contains_key(**k))
                .map(|k| k.to_string())
                .collect(),
            unavailable: s.unavailable.clone(),
            ..Default::default()
        })
    }

    async fn describe(&self, knob: &str) -> Result<KnobDescription> {
        e(self.describe_knob(knob))
    }

    async fn release(&self, knobs: &[String]) -> Result<()> {
        e(self.release_as(HOSTD_CALLER, knobs))
    }

    async fn take_control(&self, knobs: &[String]) -> Result<()> {
        e(self.take_control_as(HOSTD_CALLER, knobs))
    }

    async fn boost(&self) -> Result<BoostState> {
        self.knob_gate("boost")?;
        Ok(self.boost_state())
    }

    async fn set_boost(&self, set: &BoostSet) -> Result<u32> {
        self.knob_gate("boost")?;
        let (mode, limit, offset) = boost_args(set, &self.boost_state())?;
        e(self.set_boost_as(HOSTD_CALLER, &mode, limit, offset))
    }

    async fn epp(&self) -> Result<EppState> {
        self.knob_gate("epp")?;
        Ok(self.epp_state())
    }

    async fn set_epp(&self, by_type: &BTreeMap<String, String>) -> Result<()> {
        self.knob_gate("epp")?;
        e(self.set_epp_as(HOSTD_CALLER, by_type))
    }

    async fn cpu_limits(&self) -> Result<CpuLimitsState> {
        self.knob_gate("cpuLimits")?;
        Ok(self.cpu_limits_state())
    }

    async fn set_cpu_limits(&self, set: &CpuLimitsSet) -> Result<()> {
        self.knob_gate("cpuLimits")?;
        e(self.set_cpu_limits_as(HOSTD_CALLER, set))
    }

    async fn soc_balance(&self) -> Result<SocBalanceState> {
        self.knob_gate("socBalance")?;
        Ok(self.soc_state())
    }

    async fn set_soc_balance(&self, balance: u32, offset: u32) -> Result<()> {
        self.knob_gate("socBalance")?;
        e(self.set_soc_as(HOSTD_CALLER, balance, offset))
    }

    async fn gpu_range(&self) -> Result<GpuRangeState> {
        self.knob_gate("gpuRange")?;
        Ok(self.gpu_range_state())
    }

    async fn set_gpu_range(&self, min_mhz: u32, max_mhz: u32) -> Result<()> {
        self.knob_gate("gpuRange")?;
        e(self.set_gpu_range_as(HOSTD_CALLER, min_mhz, max_mhz))
    }

    async fn fan(&self) -> Result<FanState> {
        self.knob_gate("fan")?;
        Ok(self.fan_state())
    }

    async fn set_fan(&self, mode: &str) -> Result<()> {
        self.knob_gate("fan")?;
        e(self.set_fan_as(HOSTD_CALLER, mode))
    }

    async fn charge_behaviour(&self) -> Result<ChargeBehaviourState> {
        self.knob_gate("chargeBehaviour")?;
        Ok(self.charge_state())
    }

    async fn set_charge_behaviour(&self, value: &str) -> Result<()> {
        self.knob_gate("chargeBehaviour")?;
        e(self.set_charge_as(HOSTD_CALLER, value))
    }

    async fn package_power(&self) -> Result<PackagePower> {
        self.knob_gate("packagePower")?;
        e(self.sample())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn leases_defaults_and_faults() {
        let hw = FakeHw1::oxp3();
        // A non-default set takes the lease; another caller is Busy naming the holder.
        hw.set_fan_as(":1.5", "max").unwrap();
        assert_eq!(hw.lease_holder("fan").as_deref(), Some(":1.5"));
        let f = hw.set_fan_as(":1.6", "quiet").unwrap_err();
        assert_eq!(
            (f.name, f.message.as_str()),
            (error_name::BUSY, "lease::1.5")
        );
        assert_eq!(f.to_error().code(), "EBUSY");
        // Setting the default ends it.
        hw.set_fan_as(":1.5", "auto").unwrap();
        assert_eq!(hw.lease_holder("fan"), None);
        // Release restores defaults unless overridden; non-leased ids are InvalidArgs.
        hw.set_boost_as(":1.5", "manual", 40, 0).unwrap();
        assert_eq!(hw.boost_state().effective, 40);
        assert_eq!(
            hw.release_as(":1.5", &["tdp".into()])
                .unwrap_err()
                .to_error()
                .code(),
            "EINVAL"
        );
        hw.release_as(":1.5", &[]).unwrap();
        assert_eq!(hw.boost_state().mode, "firmware");
        // follow recomputes with Steam's PL1.
        hw.set_boost_as(":1.5", "follow", 0, 10).unwrap();
        hw.set_tdp(30);
        assert_eq!(hw.boost_state().effective, 40);
        // Disconnect returns the knobs to defaults.
        hw.set_charge_as(":1.5", "inhibit-charge-awake").unwrap();
        hw.disconnect(":1.5");
        assert_eq!(hw.charge_state().value, "auto");
        assert_eq!(hw.boost_state().mode, "firmware");
        assert!(hw
            .changes()
            .iter()
            .any(|c| c.reason == "reverted-disconnect"));
        // minPerfPct above the snapshot needs AC.
        let set = CpuLimitsSet {
            min_perf_pct: Some(40),
            ..Default::default()
        };
        assert_eq!(
            hw.set_cpu_limits_as(":1.5", &set).unwrap_err().message,
            "battery"
        );
        hw.set_ac(true);
        hw.set_cpu_limits_as(":1.5", &set).unwrap();
        hw.set_ac(false);
        assert_eq!(hw.cpu_limits_state().min_perf_pct, 9);
        // Faults map per the §11.5 table.
        hw.set_authorized(false);
        assert_eq!(
            hw.set_fan_as(":1.5", "max").unwrap_err().to_error().code(),
            "EBUSY"
        );
        hw.set_authorized(true);
        hw.set_unavailable("fan", Some("kernel"));
        assert_eq!(hw.set_fan("max").await.unwrap_err().code(), "ENOTSUP");
        hw.drop_writes("gpuRange", true);
        let err = hw.set_gpu_range(200, 2000).await.unwrap_err();
        assert!(err.to_string().contains("not applied"), "{err}");
        assert_eq!(hw.set_soc_balance(6, 0).await.unwrap_err().code(), "EINVAL");
    }
}
