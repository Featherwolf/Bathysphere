// SPDX-License-Identifier: GPL-2.0-or-later
//! The `system.*` and `display.look.*` broker methods (§5.3), on [`Core`].
//!
//! Every set, in order: safe mode (`EPERM`), an open surface of the plugin (`EPERM`), the
//! knob's backend now (`ENOTSUP` with the reason), another plugin's lease (`EBUSY` naming it),
//! the value against the backend's current range, hostd's device table and the hard limits
//! (`EINVAL`, nothing written, never clamped), the host confirm when one is needed (Home or the
//! overlay only: `EBUSY` without one, `EPERM` when declined), then under the knob's write lock
//! the lease again, the write, and the read-back within 1 s (`EBUSY` naming the owner on a
//! mismatch, reported as `hardware.changed {reason: not-applied}`). A successful write of a
//! leased knob takes the lease.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use bathys_proto::hardware::{ChangeReason, Knob};
use bathys_proto::rpc::broker::{
    self as pb, ActiveRule, BluetoothConnectParams, BluetoothSetParams, Boost, HardwareReleaseParams, LookSetParams,
    Profiles, ProfilesSetParams, ReadBack, RuleSet, SensorsParams, Tdp,
};
use bathys_system::hw1::{BoostSet, CpuLimitsSet};
use bathys_system::hw_bounds::DeviceBounds;
use bathys_system::steamos_manager::HwInterface;

use super::confirm::{self, Confirmable};
use super::knobs::{charge_bounds, out_of_range, tdp_bounds, Route};
use super::service::{ActiveLook, Core, LeaseEnd};
use super::{looks, report, sysfs};
use crate::supervisor::DialogTarget;
use crate::types::{internal, rpc_err, CallCtx, ErrorCode, Permission, PluginCtx, PluginId, RpcResult, RpcResultExt};

/// One knob write, from a set method's params or a rule.
#[derive(Debug, Clone, PartialEq)]
pub enum Write {
    /// `system.tdp.set`.
    Tdp(u32),
    /// `system.gpu.set`.
    Gpu {
        /// Level.
        level: String,
        /// Manual clock.
        clock: Option<u32>,
    },
    /// `system.gpu.powerProfile.set`.
    GpuPowerProfile(String),
    /// `system.profile.set`.
    Profile(String),
    /// `system.cpuBoost.set`.
    CpuBoost(bool),
    /// `system.cpuGovernor.set`.
    Governor(String),
    /// `system.energy.set`.
    Energy(String),
    /// `system.boost.set`.
    Boost(BoostSet),
    /// `system.epp.set`.
    Epp(BTreeMap<String, String>),
    /// `system.cpuLimits.set`.
    CpuLimits(CpuLimitsSet),
    /// `system.socBalance.set` (balance, offset).
    Soc(u32, u32),
    /// `system.gpu.range.set` (min, max MHz).
    GpuRange(u32, u32),
    /// `system.fan.set`.
    Fan(String),
    /// `system.chargeLimit.set`.
    ChargeLimit(u8),
    /// `system.chargeBehaviour.set`.
    ChargeBehaviour(String),
}

fn de<T: DeserializeOwned>(p: &Value) -> RpcResult<T> {
    serde_json::from_value(p.clone()).map_err(|e| rpc_err(ErrorCode::Einval, e.to_string()))
}

/// A whole number of a unit the backend takes (Hw1 values are integers, §11.5).
fn whole(what: &str, v: f64) -> RpcResult<u32> {
    if v.is_finite() && v >= 0.0 && v.fract() == 0.0 && v <= f64::from(u32::MAX) {
        Ok(v as u32)
    } else {
        Err(rpc_err(ErrorCode::Einval, format!("`{what}` must be a whole number")))
    }
}

fn boost_set(p: &pb::BoostSetParams) -> RpcResult<BoostSet> {
    Ok(BoostSet {
        mode: p.mode.clone(),
        watts: p.watts.map(|w| whole("watts", w)).transpose()?,
        offset_w: p.offset_w.map(|w| whole("offsetW", w)).transpose()?,
    })
}

fn cpu_limits_set(p: &pb::CpuLimitsSetParams) -> CpuLimitsSet {
    CpuLimitsSet {
        max_perf_pct: p.max_perf_pct,
        min_perf_pct: p.min_perf_pct,
        core_type_max_mhz: p.core_type_max_mhz.clone(),
    }
}

impl Write {
    /// The knob it writes.
    pub fn knob(&self) -> Knob {
        match self {
            Write::Tdp(_) => Knob::Tdp,
            Write::Gpu { .. } => Knob::Gpu,
            Write::GpuPowerProfile(_) => Knob::GpuPowerProfile,
            Write::Profile(_) => Knob::Profile,
            Write::CpuBoost(_) => Knob::CpuBoost,
            Write::Governor(_) => Knob::Governor,
            Write::Energy(_) => Knob::Energy,
            Write::Boost(_) => Knob::Boost,
            Write::Epp(_) => Knob::Epp,
            Write::CpuLimits(_) => Knob::CpuLimits,
            Write::Soc(..) => Knob::SocBalance,
            Write::GpuRange(..) => Knob::GpuRange,
            Write::Fan(_) => Knob::Fan,
            Write::ChargeLimit(_) => Knob::ChargeLimit,
            Write::ChargeBehaviour(_) => Knob::ChargeBehaviour,
        }
    }

    /// From a set method's (normalized) params.
    pub fn from_params(method: &str, p: &Value) -> RpcResult<Write> {
        Ok(match method {
            "system.tdp.set" => Write::Tdp(de::<pb::TdpSetParams>(p)?.watts),
            "system.gpu.set" => {
                let g: pb::GpuSetParams = de(p)?;
                Write::Gpu { level: g.level, clock: g.clock_mhz }
            }
            "system.gpu.powerProfile.set" => Write::GpuPowerProfile(de::<pb::ProfileSetParams>(p)?.profile),
            "system.gpu.range.set" => {
                let g: pb::GpuRangeSetParams = de(p)?;
                Write::GpuRange(g.min_mhz, g.max_mhz)
            }
            "system.profile.set" => Write::Profile(de::<pb::ProfileSetParams>(p)?.profile),
            "system.cpuBoost.set" => Write::CpuBoost(de::<pb::CpuBoost>(p)?.enabled),
            "system.cpuGovernor.set" => Write::Governor(de::<pb::GovernorSetParams>(p)?.governor),
            "system.energy.set" => Write::Energy(de::<pb::EnergySetParams>(p)?.profile),
            "system.boost.set" => Write::Boost(boost_set(&de(p)?)?),
            "system.epp.set" => Write::Epp(de::<pb::EppSetParams>(p)?.by_type),
            "system.cpuLimits.set" => Write::CpuLimits(cpu_limits_set(&de(p)?)),
            "system.socBalance.set" => {
                let s: pb::SocBalanceSetParams = de(p)?;
                Write::Soc(whole("balance", s.balance)?, whole("offset", s.offset)?)
            }
            "system.chargeLimit.set" => Write::ChargeLimit(de::<pb::ChargeLimitSetParams>(p)?.percent),
            "system.chargeBehaviour.set" => Write::ChargeBehaviour(de::<pb::ChargeBehaviourSetParams>(p)?.value),
            "system.fan.set" => Write::Fan(de::<pb::FanSetParams>(p)?.mode),
            other => return Err(rpc_err(ErrorCode::Einval, format!("`{other}` is not a hardware set method"))),
        })
    }

    /// What a rule's `set` writes to `knob` (`None`: the rule leaves it out).
    pub fn from_rule(set: &RuleSet, knob: Knob) -> RpcResult<Option<Write>> {
        Ok(match knob {
            Knob::Boost => set.boost.as_ref().map(boost_set).transpose()?.map(Write::Boost),
            Knob::Energy => set.energy.clone().map(Write::Energy),
            Knob::Epp => set.epp.clone().map(Write::Epp),
            Knob::CpuLimits => set.cpu_limits.as_ref().map(|c| Write::CpuLimits(cpu_limits_set(c))),
            Knob::SocBalance => match &set.soc_balance {
                Some(s) => Some(Write::Soc(whole("balance", s.balance)?, whole("offset", s.offset)?)),
                None => None,
            },
            Knob::GpuRange => set.gpu_range.map(|g| Write::GpuRange(g.min_mhz, g.max_mhz)),
            Knob::Fan => set.fan.clone().map(Write::Fan),
            Knob::ChargeBehaviour => set.charge_behaviour.clone().map(Write::ChargeBehaviour),
            _ => None,
        })
    }

    /// From an observed value (`Core::current_value`), for Take control's one write.
    fn from_value(knob: Knob, v: &Value) -> Option<Write> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_owned);
        Some(match knob {
            Knob::Governor => Write::Governor(s("governor")?),
            Knob::Fan => Write::Fan(s("mode")?),
            Knob::Energy => {
                let held = v.get("held").and_then(Value::as_bool)?;
                Write::Energy(if held { s("profile")? } else { bathys_system::power_profiles::BALANCED.to_owned() })
            }
            _ => return None,
        })
    }

    /// Does the observed value `cur` (`Core::current_value`) show this write applied?
    pub fn applied(&self, cur: &Value) -> bool {
        let n = |k: &str| cur.get(k).and_then(Value::as_u64);
        let s = |k: &str| cur.get(k).and_then(Value::as_str);
        match self {
            Write::Tdp(w) => n("watts") == Some(u64::from(*w)),
            Write::Gpu { level, clock } => {
                s("level") == Some(level.as_str()) && clock.is_none_or(|c| n("clockMhz") == Some(u64::from(c)))
            }
            Write::GpuPowerProfile(p) | Write::Profile(p) => s("profile") == Some(p.as_str()),
            Write::CpuBoost(b) => cur.get("enabled").and_then(Value::as_bool) == Some(*b),
            Write::Governor(g) => s("governor") == Some(g.as_str()),
            Write::Energy(p) => {
                let held = cur.get("held").and_then(Value::as_bool) == Some(true);
                if bathys_system::power_profiles::HOLDABLE.contains(&p.as_str()) {
                    held && s("profile") == Some(p.as_str())
                } else {
                    !held
                }
            }
            Write::Boost(b) => {
                s("mode") == Some(b.mode.as_str())
                    && b.watts.is_none_or(|w| n("watts") == Some(u64::from(w)))
                    && (b.mode != pb::BOOST_FOLLOW || n("offsetW") == Some(u64::from(b.offset_w.unwrap_or(0))))
            }
            Write::Epp(map) => {
                let Some(by) = cur.get("byType").and_then(Value::as_object) else { return false };
                match map.get("all") {
                    Some(v) => !by.is_empty() && by.values().all(|x| x.as_str() == Some(v.as_str())),
                    None => map.iter().all(|(k, v)| by.get(k).and_then(Value::as_str) == Some(v.as_str())),
                }
            }
            Write::CpuLimits(c) => {
                c.max_perf_pct.is_none_or(|m| n("maxPerfPct") == Some(u64::from(m)))
                    && c.min_perf_pct.is_none_or(|m| n("minPerfPct") == Some(u64::from(m)))
                    && c.core_type_max_mhz.as_ref().is_none_or(|map| {
                        map.iter().all(|(k, v)| {
                            cur.pointer(&format!("/coreTypeMaxMhz/{k}")).and_then(Value::as_u64) == Some(u64::from(*v))
                        })
                    })
            }
            Write::Soc(b, o) => n("balance") == Some(u64::from(*b)) && n("offset") == Some(u64::from(*o)),
            Write::GpuRange(a, b) => n("minMhz") == Some(u64::from(*a)) && n("maxMhz") == Some(u64::from(*b)),
            Write::Fan(m) => s("mode") == Some(m.as_str()),
            Write::ChargeLimit(p) => n("percent") == Some(u64::from(*p)),
            Write::ChargeBehaviour(v) => s("value") == Some(v.as_str()),
        }
    }
}

fn choice(what: &str, v: &str, available: &[String]) -> RpcResult<()> {
    if available.iter().any(|a| a == v) {
        Ok(())
    } else {
        Err(rpc_err(ErrorCode::Einval, format!("{what} `{v}` is not one of {available:?}; nothing was written")))
    }
}

fn within(what: &str, v: u32, lo: u32, hi: u32) -> RpcResult<()> {
    if v < lo || v > hi {
        return Err(out_of_range(what, v, lo, hi));
    }
    Ok(())
}

fn to_json<T: serde::Serialize>(v: &T) -> RpcResult<Value> {
    serde_json::to_value(v).map_err(|e| internal(e.to_string()))
}

/// The knob a `system.<x>.get` method reads.
pub fn knob_of_get(method: &str) -> Option<Knob> {
    let stem = method.strip_suffix(".get")?;
    Knob::of_set_method(&format!("{stem}.set"))
}

impl Core {
    /// Serve one routed broker method.
    pub async fn call(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value> {
        let plugin = &call.plugin;
        match method {
            "system.info" => {
                let root = self.cfg.fs_root.clone();
                let id = plugin.id.clone();
                let info = tokio::task::spawn_blocking(move || sysfs::system_info(&root, &id))
                    .await
                    .map_err(|e| internal(e.to_string()))?;
                to_json(&info)
            }
            "system.hardware.get" => to_json(&report::plugin_view(self, plugin).await),
            "system.hardware.release" => {
                let p: HardwareReleaseParams = de(p)?;
                let knobs = p.knobs.unwrap_or_else(|| Knob::ALL.into_iter().filter(|k| k.is_leased()).collect());
                for k in knobs {
                    let mine = self.st().leases.holder(k) == Some(&plugin.id);
                    if mine {
                        self.end_lease(k, LeaseEnd::Plugin).await;
                    }
                }
                Ok(json!({}))
            }
            "system.sensors.read" => self.sensors(plugin, de(p)?).await,
            "system.power.conflicts" => {
                let snap = self.snapshot().await;
                let c = self.detect_conflicts(&snap).await;
                self.st().conflicts = c.clone();
                to_json(&c)
            }
            "system.profiles.get" => self.profiles_get(&plugin.id),
            "system.profiles.set" => {
                self.profiles_set(plugin, de(p)?).await?;
                Ok(json!({}))
            }
            "system.profiles.clear" => {
                self.profiles_clear(&plugin.id).await?;
                Ok(json!({}))
            }
            "system.bluetooth.get" => to_json(&self.be().bluetooth.state().await.rpc()?),
            "system.bluetooth.set" => {
                self.bluetooth_write(plugin)?;
                self.be().bluetooth.set_powered(de::<BluetoothSetParams>(p)?.powered).await.rpc()?;
                Ok(json!({}))
            }
            "system.bluetooth.connect" => {
                self.bluetooth_write(plugin)?;
                let p: BluetoothConnectParams = de(p)?;
                self.be().bluetooth.set_connected(&p.address, p.connected).await.rpc()?;
                Ok(json!({}))
            }
            "display.look.set" => {
                self.look_set(plugin, &de::<LookSetParams>(p)?.id).await?;
                Ok(json!({}))
            }
            "display.look.clear" => {
                self.clear_look_of(&plugin.id).await;
                Ok(json!({}))
            }
            m => {
                if let Some(k) = knob_of_get(m) {
                    return self.get(k, plugin).await;
                }
                if Knob::of_set_method(m).is_some() {
                    self.set(plugin, Write::from_params(m, p)?).await?;
                    return Ok(json!({}));
                }
                Err(rpc_err(ErrorCode::Einval, format!("unknown method `{m}`")))
            }
        }
    }

    // --- gets ----------------------------------------------------------------------------------

    /// A knob's `get` result (§5.3 shapes).
    pub async fn get(&self, knob: Knob, plugin: &PluginCtx) -> RpcResult<Value> {
        let snap = self.snapshot().await;
        let route = snap.resolve(knob).require(knob)?;
        let table = snap.table(&self.cfg.fs_root);
        let be = self.be();
        match (knob, &route) {
            (Knob::Tdp, _) => {
                let t = be.som.tdp().await.rpc()?;
                let (min, max) = tdp_bounds(t.min, t.max, table)?;
                let mut out = Tdp { watts: t.watts, min, max, effective: None, capped: None };
                let cooperative =
                    snap.som.as_ref().and_then(|p| p.remote(HwInterface::TdpLimit1)).is_some_and(|r| r.cooperative);
                if cooperative && snap.provider_usable().is_ok() {
                    if let Ok(d) = be.hw1.describe("tdp").await {
                        let held = d.value.as_ref().and_then(Value::as_u64);
                        let eff = d.effective.as_ref().and_then(Value::as_u64);
                        if let (Some(h), Some(e)) = (held, eff) {
                            if e < h {
                                out.effective = u32::try_from(e).ok();
                                out.capped = Some(pb::Capped::Battery);
                            }
                        }
                    }
                }
                to_json(&out)
            }
            (Knob::Gpu, _) => to_json(&be.som.gpu().await.rpc()?),
            (Knob::GpuPowerProfile, _) => to_json(&be.som.gpu_power_profile().await.rpc()?),
            (Knob::Profile, _) => to_json(&be.som.profile().await.rpc()?),
            (Knob::CpuBoost, _) => to_json(&be.som.cpu_boost().await.rpc()?),
            (Knob::Governor, _) => to_json(&be.som.governor().await.rpc()?),
            (Knob::Energy, _) => to_json(&be.energy.energy(plugin.id.as_str()).await.rpc()?),
            (Knob::Boost, _) => {
                let b = be.hw1.boost().await.rpc()?;
                to_json(&Boost {
                    mode: b.mode,
                    modes: b.modes,
                    watts: f64::from(b.watts),
                    offset_w: f64::from(b.offset_w),
                    min: f64::from(b.min),
                    max: f64::from(b.max),
                    offset_max: f64::from(b.offset_max),
                    effective: f64::from(b.effective),
                })
            }
            (Knob::Epp, _) => to_json(&be.hw1.epp().await.rpc()?),
            (Knob::CpuLimits, _) => to_json(&be.hw1.cpu_limits().await.rpc()?),
            (Knob::SocBalance, _) => to_json(&be.hw1.soc_balance().await.rpc()?),
            (Knob::GpuRange, _) => to_json(&be.hw1.gpu_range().await.rpc()?),
            (Knob::Fan, Route::Som(_)) => to_json(&be.som.fan().await.rpc()?),
            (Knob::Fan, _) => to_json(&be.hw1.fan().await.rpc()?),
            (Knob::ChargeLimit, _) => {
                let c = be.som.charge_limit().await.rpc()?;
                let (min, max) = charge_bounds(c.min, c.max, table)?;
                to_json(&pb::ChargeLimit { percent: c.percent, min, max })
            }
            (Knob::ChargeBehaviour, _) => to_json(&be.hw1.charge_behaviour().await.rpc()?),
            (Knob::PackagePower, _) => {
                Err(rpc_err(ErrorCode::Einval, "packagePower is read through system.sensors.read"))
            }
        }
    }

    /// The knob's value as hostd compares it (read-back, override detection, restore).
    pub async fn current_value(&self, knob: Knob) -> RpcResult<Value> {
        let holder = self.st().leases.holder(knob).cloned();
        self.current_value_for(knob, holder.as_ref()).await
    }

    async fn current_value_for(&self, knob: Knob, plugin: Option<&PluginId>) -> RpcResult<Value> {
        let be = self.be();
        Ok(match knob {
            Knob::Tdp => json!({"watts": be.som.tdp().await.rpc()?.watts}),
            Knob::Gpu => {
                let g = be.som.gpu().await.rpc()?;
                let mut v = json!({"level": g.level});
                if let Some(c) = g.clock_mhz {
                    v["clockMhz"] = json!(c);
                }
                v
            }
            Knob::GpuPowerProfile => json!({"profile": be.som.gpu_power_profile().await.rpc()?.profile}),
            Knob::Profile => json!({"profile": be.som.profile().await.rpc()?.profile}),
            Knob::CpuBoost => json!({"enabled": be.som.cpu_boost().await.rpc()?.enabled}),
            Knob::Governor => json!({"governor": be.som.governor().await.rpc()?.governor}),
            Knob::Energy => {
                let app = plugin.map(PluginId::as_str).unwrap_or(bathys_proto::api::HOST_PLUGIN_ID);
                let e = be.energy.energy(app).await.rpc()?;
                json!({"profile": e.profile, "held": e.held})
            }
            Knob::Boost => {
                let b = be.hw1.boost().await.rpc()?;
                json!({"mode": b.mode, "watts": b.watts, "offsetW": b.offset_w})
            }
            Knob::Epp => json!({"byType": be.hw1.epp().await.rpc()?.by_type}),
            Knob::CpuLimits => {
                let c = be.hw1.cpu_limits().await.rpc()?;
                json!({"maxPerfPct": c.max_perf_pct, "minPerfPct": c.min_perf_pct, "coreTypeMaxMhz": c.core_type_max_mhz})
            }
            Knob::SocBalance => {
                let s = be.hw1.soc_balance().await.rpc()?;
                json!({"balance": s.balance, "offset": s.offset})
            }
            Knob::GpuRange => {
                let g = be.hw1.gpu_range().await.rpc()?;
                json!({"minMhz": g.min_mhz, "maxMhz": g.max_mhz})
            }
            Knob::Fan => {
                let snap_fan = be.som.probe().await.ok().is_some_and(|p| p.fan.is_some());
                let f = if snap_fan { be.som.fan().await.rpc()? } else { be.hw1.fan().await.rpc()? };
                json!({"mode": f.mode})
            }
            Knob::ChargeLimit => json!({"percent": be.som.charge_limit().await.rpc()?.percent}),
            Knob::ChargeBehaviour => json!({"value": be.hw1.charge_behaviour().await.rpc()?.value}),
            Knob::PackagePower => return Err(rpc_err(ErrorCode::Einval, "packagePower has no value to compare")),
        })
    }

    // --- validation ------------------------------------------------------------------------------

    /// Check `w` against the backend's current range, hostd's table and the hard limits
    /// (`EINVAL`, nothing written). Returns what a confirm would be about. `for_rule`: a rule
    /// being stored, whose `minPerfPct` [`super::rules::check_ac_only`] already confined to
    /// `power: "ac"` rules, so the power source now does not matter. Every write (a plugin's set,
    /// a rule applied) needs AC now for `minPerfPct` (`EBUSY`); for a rule this is defence in
    /// depth: a `power: "ac"` rule still wins during the 2 s debounce after an unplug.
    pub async fn validate(
        &self,
        w: &Write,
        route: &Route,
        table: Option<&'static DeviceBounds>,
        plugin: &PluginId,
        for_rule: bool,
    ) -> RpcResult<Option<Confirmable>> {
        let be = self.be();
        match w {
            Write::Tdp(v) => {
                let t = be.som.tdp().await.rpc()?;
                let (lo, hi) = tdp_bounds(t.min, t.max, table)?;
                within("TDP (W)", *v, lo, hi)?;
            }
            Write::Gpu { level, clock } => {
                let g = be.som.gpu().await.rpc()?;
                choice("GPU level", level, &g.levels)?;
                if let Some(c) = clock {
                    if level != bathys_system::steamos_manager::GPU_LEVEL_MANUAL {
                        return Err(rpc_err(ErrorCode::Einval, "`clockMhz` needs the level `manual`"));
                    }
                    let (Some(lo), Some(hi)) = (g.min, g.max) else {
                        return Err(rpc_err(ErrorCode::Enotsup, "the manual GPU clock range is not reported"));
                    };
                    within("GPU clock (MHz)", *c, lo, hi)?;
                }
            }
            Write::GpuPowerProfile(p) => {
                choice("GPU power profile", p, &be.som.gpu_power_profile().await.rpc()?.available)?
            }
            Write::Profile(p) => choice("performance profile", p, &be.som.profile().await.rpc()?.available)?,
            Write::CpuBoost(_) => {
                be.som.cpu_boost().await.rpc()?;
            }
            Write::Governor(g) => choice("governor", g, &be.som.governor().await.rpc()?.available)?,
            Write::Energy(p) => choice("energy profile", p, &be.energy.energy(plugin.as_str()).await.rpc()?.available)?,
            Write::Boost(b) => {
                let s = be.hw1.boost().await.rpc()?;
                choice("boost mode", &b.mode, &s.modes)?;
                match b.mode.as_str() {
                    pb::BOOST_MANUAL => {
                        let w = b.watts.ok_or_else(|| rpc_err(ErrorCode::Einval, "mode `manual` needs `watts`"))?;
                        within("boost (W)", w, s.min, s.max)?;
                        let (lo, hi) = bathys_proto::hardware::hard_limits::RAPL_MW;
                        within("boost (W)", w, lo.div_ceil(1000), hi / 1000)?;
                    }
                    pb::BOOST_FOLLOW => within("boost offset (W)", b.offset_w.unwrap_or(0), 0, s.offset_max)?,
                    _ => {}
                }
            }
            Write::Epp(map) => {
                let s = be.hw1.epp().await.rpc()?;
                if map.contains_key("all") && map.len() > 1 {
                    return Err(rpc_err(ErrorCode::Einval, "`all` cannot be combined with per-type keys"));
                }
                for (k, v) in map {
                    choice("core type", k, &s.types)?;
                    choice("energy preference", v, &s.available)?;
                }
            }
            Write::CpuLimits(c) => {
                let s = be.hw1.cpu_limits().await.rpc()?;
                let floor = s.max_perf_pct_min.max(bathys_proto::hardware::hard_limits::MIN_MAX_PERF_PCT);
                if let Some(m) = c.max_perf_pct {
                    within("maxPerfPct", m, floor, 100)?;
                }
                if let Some(m) = c.min_perf_pct {
                    let cap = table
                        .map_or(50, |t| t.min_perf_pct_ac_only_max)
                        .min(50)
                        .min(c.max_perf_pct.unwrap_or(s.max_perf_pct));
                    within("minPerfPct", m, 0, cap)?;
                    if !for_rule && !self.on_ac() {
                        return Err(rpc_err(ErrorCode::Ebusy, "`minPerfPct` is accepted only while on AC"));
                    }
                }
                if let Some(map) = &c.core_type_max_mhz {
                    for (k, v) in map {
                        let [lo, hi] = *s.core_type_range.get(k).ok_or_else(|| {
                            rpc_err(ErrorCode::Einval, format!("core type `{k}` is not one of the provider's"))
                        })?;
                        within(&format!("coreTypeMaxMhz.{k}"), *v, lo, hi)?;
                    }
                }
            }
            Write::Soc(b, o) => {
                let s = be.hw1.soc_balance().await.rpc()?;
                within("balance", *b, s.balance_min, s.balance_max)?;
                within("offset", *o, 0, s.offset_max)?;
            }
            Write::GpuRange(a, b) => {
                let g = be.hw1.gpu_range().await.rpc()?;
                if !(g.floor_mhz <= *a && a <= b && *b <= g.ceil_mhz) {
                    return Err(rpc_err(
                        ErrorCode::Einval,
                        format!(
                            "the GPU range must satisfy {} ≤ minMhz ≤ maxMhz ≤ {}; nothing was written",
                            g.floor_mhz, g.ceil_mhz
                        ),
                    ));
                }
            }
            Write::Fan(m) => {
                return Ok(Some(match route {
                    Route::Som(_) => {
                        choice("fan mode", m, &be.som.fan().await.rpc()?.modes)?;
                        Confirmable::Fan {
                            mode: m.clone(),
                            default: SOM_FAN_DEFAULT.into(),
                            revert_c: None,
                            steamos: true,
                        }
                    }
                    _ => {
                        let f = be.hw1.fan().await.rpc()?;
                        choice("fan mode", m, &f.modes)?;
                        let default = be
                            .hw1
                            .describe("fan")
                            .await
                            .ok()
                            .and_then(|d| d.default.and_then(|v| v.as_str().map(str::to_owned)))
                            .unwrap_or_else(|| "auto".into());
                        Confirmable::Fan {
                            mode: m.clone(),
                            default,
                            revert_c: table.map(|t| t.fan_revert_c),
                            steamos: false,
                        }
                    }
                }));
            }
            Write::ChargeLimit(p) => {
                let c = be.som.charge_limit().await.rpc()?;
                let (lo, hi) = charge_bounds(c.min, c.max, table)?;
                within("charge limit (%)", u32::from(*p), u32::from(lo), u32::from(hi))?;
                return Ok(Some(Confirmable::ChargeLimit(*p)));
            }
            Write::ChargeBehaviour(v) => {
                choice("charge behaviour", v, &be.hw1.charge_behaviour().await.rpc()?.available)?;
                return Ok(Some(Confirmable::ChargeBehaviour(v.clone())));
            }
        }
        Ok(None)
    }

    /// On AC now (a device without a battery is on mains).
    pub fn on_ac(&self) -> bool {
        self.st().power.as_ref().is_none_or(sysfs::PowerSupply::ac)
    }

    // --- confirms ------------------------------------------------------------------------------

    async fn ask_confirm(&self, plugin: &PluginCtx, c: &Confirmable) -> RpcResult<()> {
        let home = || {
            rpc_err(
                ErrorCode::Ebusy,
                "confirm in Bathysphere Home: open this plugin in Home or the overlay to allow the change",
            )
        };
        let target =
            self.ctx.svc().supervisor.dialog_target(&plugin.id, DialogTarget::HomeOrOverlay).ok_or_else(home)?;
        let answer = match self.ctx.svc().dialogs.show(target, c.dialog(plugin)).await {
            Ok(a) => a,
            Err(e) if e.code == ErrorCode::Einval => return Err(home()),
            Err(e) => return Err(e),
        };
        if answer != Some(true) {
            return Err(rpc_err(ErrorCode::Eperm, "the hardware change was not allowed"));
        }
        confirm::remember(&self.ctx, plugin, c.knob())
    }

    // --- writes --------------------------------------------------------------------------------

    fn check_lease(&self, knob: Knob, plugin: &PluginId) -> RpcResult<()> {
        let holder = self.st().leases.check(knob, plugin).err();
        match holder {
            Some(h) => Err(rpc_err(
                ErrorCode::Ebusy,
                format!(
                    "`{knob}` is leased by {}; the lease can be moved in Bathysphere Home, Hardware",
                    self.plugin_name(&h)
                ),
            )),
            None => Ok(()),
        }
    }

    /// Bluetooth's writes, as a set's first checks: none in safe mode, and only with an open surface of the plugin.
    fn bluetooth_write(&self, plugin: &PluginCtx) -> RpcResult<()> {
        self.no_writes_in_safe_mode()?;
        if !self.ctx.svc().supervisor.has_open_surface(&plugin.id) {
            return Err(rpc_err(ErrorCode::Eperm, "Bluetooth changes need an open surface of the plugin"));
        }
        Ok(())
    }

    /// A plugin's set (§5.3; module docs for the order of checks).
    pub async fn set(&self, plugin: &Arc<PluginCtx>, w: Write) -> RpcResult<()> {
        self.no_writes_in_safe_mode()?;
        if !self.ctx.svc().supervisor.has_open_surface(&plugin.id) {
            return Err(rpc_err(ErrorCode::Eperm, "hardware set methods need an open surface of the plugin"));
        }
        let k = w.knob();
        let snap = self.snapshot().await;
        let res = snap.resolve(k);
        let route = res.require(k)?;
        self.check_lease(k, &plugin.id)?;
        let table = snap.table(&self.cfg.fs_root);
        if let Some(c) = self.validate(&w, &route, table, &plugin.id, false).await? {
            if c.needs_confirm() && !confirm::remembered(&self.ctx, plugin, k) {
                self.ask_confirm(plugin, &c).await?;
            }
        }
        let _wl = self.knob_lock(k).lock().await;
        self.check_lease(k, &plugin.id)?;
        self.write_locked(&plugin.id, &w, &route, &res.backend, ChangeReason::Changed, false).await
    }

    /// A rule's write (the plugin holds the lease; no prompt: a missing confirm fails).
    pub async fn write_from_rule(&self, plugin: &Arc<PluginCtx>, w: &Write) -> RpcResult<()> {
        let k = w.knob();
        let snap = self.snapshot().await;
        let res = snap.resolve(k);
        let route = res.require(k)?;
        self.check_lease(k, &plugin.id)?;
        let table = snap.table(&self.cfg.fs_root);
        if let Some(c) = self.validate(w, &route, table, &plugin.id, false).await? {
            if c.needs_confirm() && !confirm::remembered(&self.ctx, plugin, k) {
                return Err(rpc_err(
                    ErrorCode::Eperm,
                    format!("the hardware confirm for `{k}` was withdrawn; set the rules again"),
                ));
            }
        }
        let _wl = self.knob_lock(k).lock().await;
        self.check_lease(k, &plugin.id)?;
        if let Ok(cur) = self.current_value_for(k, Some(&plugin.id)).await {
            if w.applied(&cur) {
                let mut st = self.st();
                st.last_written.insert(k, (plugin.id.clone(), cur.clone()));
                st.last_seen.insert(k, cur);
                return Ok(());
            }
        }
        self.write_locked(&plugin.id, w, &route, &res.backend, ChangeReason::Rule, true).await
    }

    async fn backend_write(&self, w: &Write, route: &Route, plugin: &PluginId) -> bathys_system::Result<()> {
        let be = self.be();
        match w {
            Write::Tdp(v) => be.som.set_tdp(*v).await,
            Write::Gpu { level, clock } => be.som.set_gpu(level, *clock).await,
            Write::GpuPowerProfile(p) => be.som.set_gpu_power_profile(p).await,
            Write::Profile(p) => be.som.set_profile(p).await,
            Write::CpuBoost(b) => be.som.set_cpu_boost(*b).await,
            Write::Governor(g) => be.som.set_governor(g).await,
            Write::Energy(p) => {
                let reason = format!("{} (Bathysphere)", self.plugin_name(plugin));
                be.energy.set_energy(plugin.as_str(), p, &reason).await
            }
            Write::Boost(b) => be.hw1.set_boost(b).await.map(|_| ()),
            Write::Epp(m) => be.hw1.set_epp(m).await,
            Write::CpuLimits(c) => be.hw1.set_cpu_limits(c).await,
            Write::Soc(b, o) => be.hw1.set_soc_balance(*b, *o).await,
            Write::GpuRange(a, b) => be.hw1.set_gpu_range(*a, *b).await,
            Write::Fan(m) => match route {
                Route::Som(_) => be.som.set_fan(m).await,
                _ => be.hw1.set_fan(m).await,
            },
            Write::ChargeLimit(p) => be.som.set_charge_limit(*p).await,
            Write::ChargeBehaviour(v) => be.hw1.set_charge_behaviour(v).await,
        }
    }

    fn mismatch(&self, knob: Knob, backend: &str) -> crate::types::RpcError {
        self.st().read_back.insert(knob, ReadBack::Mismatch);
        self.changed(knob, ChangeReason::NotApplied);
        let co = super::conflicts::co_writers(knob, &self.st().conflicts);
        let mut owner = backend.to_owned();
        if !co.is_empty() {
            owner.push_str(&format!("; also written by {}", co.join(", ")));
        }
        tracing::warn!(knob = knob.as_str(), "a hardware write did not read back");
        rpc_err(ErrorCode::Ebusy, format!("not applied: `{knob}` did not read back within 1 s (owner: {owner})"))
    }

    /// Write `w` (the caller holds the knob lock and checked the lease), read it back, take the
    /// lease, record and report.
    pub async fn write_locked(
        &self,
        plugin: &PluginId,
        w: &Write,
        route: &Route,
        backend: &str,
        reason: ChangeReason,
        via_rules: bool,
    ) -> RpcResult<()> {
        let k = w.knob();
        // governor and a steamos-manager fan: record the value before the plugin's first write
        // (persisted first, so a crash after the write still restores it).
        let recorded = matches!(route, Route::Som(HwInterface::CpuScaling1 | HwInterface::FanControl1));
        let before_record = if recorded {
            let new = match w {
                Write::Governor(g) => g.clone(),
                Write::Fan(m) => m.clone(),
                _ => String::new(),
            };
            let cur = self.current_value_for(k, Some(plugin)).await?;
            let cur =
                cur.get("governor").or_else(|| cur.get("mode")).and_then(Value::as_str).unwrap_or_default().to_owned();
            let prev = {
                let mut st = self.st();
                let prev = st.file.restore.get(&k).cloned();
                let before = prev.as_ref().map(|r| r.before.clone()).unwrap_or(cur);
                st.file.restore.insert(k, super::store::RestoreRecord { plugin: plugin.clone(), before, last: new });
                prev
            };
            if let Err(e) = self.save_file() {
                self.put_record(k, prev);
                return Err(e);
            }
            Some(prev)
        } else {
            None
        };
        self.own_write(k);
        let written = self.backend_write(w, route, plugin).await;
        if let Err(e) = written {
            if let Some(prev) = before_record {
                self.put_record(k, prev);
                let _ = self.save_file();
            }
            if e.code() == "EBUSY" && e.to_string().contains("not applied") {
                return Err(self.mismatch(k, backend));
            }
            // polkit refused the hold (`ENOTSUP` to the plugin); health reports it as
            // `ppd: "unauthorized"` (§8.2) until a hold works again.
            if matches!(route, Route::Energy(_)) && matches!(e, bathys_system::Error::NotAuthorized(_)) {
                self.st().ppd_unauthorized = true;
                self.ctx.emit(crate::events::Event::HealthChanged);
            }
            return Err(crate::types::IntoRpc::into_rpc(e));
        }
        let deadline = tokio::time::Instant::now() + self.cfg.timing.read_back;
        let cur = loop {
            let cur = self.current_value_for(k, Some(plugin)).await.ok();
            if cur.as_ref().is_some_and(|c| w.applied(c)) {
                break cur;
            }
            if tokio::time::Instant::now() >= deadline {
                break None;
            }
            tokio::time::sleep(self.cfg.timing.read_back_poll).await;
        };
        let Some(cur) = cur else { return Err(self.mismatch(k, backend)) };
        {
            let mut st = self.st();
            st.read_back.insert(k, ReadBack::Ok);
            st.last_written.insert(k, (plugin.clone(), cur.clone()));
            st.last_seen.insert(k, cur);
            st.overridden.remove(&k);
            if k == Knob::Energy {
                st.ppd_unauthorized = false;
            }
            st.leases.take(k, plugin, via_rules);
        }
        self.changed(k, reason);
        Ok(())
    }

    fn put_record(&self, k: Knob, prev: Option<super::store::RestoreRecord>) {
        let mut st = self.st();
        match prev {
            Some(r) => {
                st.file.restore.insert(k, r);
            }
            None => {
                st.file.restore.remove(&k);
            }
        }
    }

    /// `hardware.takeControl` (§8.2): the provider's `TakeControl`; for other leased knobs hostd
    /// clears its override mark and writes the holder's last value once.
    pub async fn take_control(&self, knob: Knob) -> RpcResult<()> {
        let snap = self.snapshot().await;
        let res = snap.resolve(knob);
        let route = res.require(knob)?;
        let _wl = self.knob_lock(knob).lock().await;
        match route {
            Route::Hw1 => {
                self.own_write(knob);
                self.be().hw1.take_control(&[knob.as_str().to_owned()]).await.rpc()?;
                self.st().overridden.remove(&knob);
            }
            _ => {
                let (holder, last) = {
                    let mut st = self.st();
                    st.overridden.remove(&knob);
                    (st.leases.holder(knob).cloned(), st.last_written.get(&knob).cloned())
                };
                if let (Some(h), Some((p, v))) = (holder, last) {
                    if h == p {
                        if let Some(w) = Write::from_value(knob, &v) {
                            self.write_locked(&h, &w, &route, &res.backend, ChangeReason::Changed, false).await?;
                            return Ok(());
                        }
                    }
                }
            }
        }
        self.changed(knob, ChangeReason::Changed);
        Ok(())
    }

    // --- sensors ---------------------------------------------------------------------------------

    async fn sensors(&self, plugin: &PluginCtx, p: SensorsParams) -> RpcResult<Value> {
        let clocks = p.gpu_clocks == Some(true) && self.ctx.svc().supervisor.has_open_surface(&plugin.id);
        let prev = self.st().idle.get(&plugin.id).copied();
        let root = self.cfg.fs_root.clone();
        let (mut s, sample) = tokio::task::spawn_blocking(move || sysfs::sensors(&root, clocks, prev))
            .await
            .map_err(|e| internal(e.to_string()))?;
        if let Some(sm) = sample {
            self.st().idle.insert(plugin.id.clone(), sm);
        }
        if plugin.has(Permission::SystemPowerAdvanced) {
            let be = self.be();
            let usable = match be.hw1.probe().await {
                Ok(pr) => matches!(
                    pr.state(|n, v| self.revocations.is_revoked(n, v)),
                    Some(bathys_system::hw1::ProviderState::Ok | bathys_system::hw1::ProviderState::GrantsMissing)
                ),
                Err(_) => false,
            };
            if usable {
                if let Ok(pp) = be.hw1.package_power().await {
                    s.package_w = Some(pp.watts());
                }
            }
        }
        to_json(&s)
    }

    // --- system.profiles -------------------------------------------------------------------------

    fn profiles_get(&self, plugin: &PluginId) -> RpcResult<Value> {
        let st = self.st();
        to_json(&Profiles {
            rules: st.file.rules.get(plugin).cloned().unwrap_or_default(),
            active: st.active.get(plugin).cloned().unwrap_or(ActiveRule { rule: None, failed: Vec::new() }),
        })
    }

    async fn profiles_set(&self, plugin: &Arc<PluginCtx>, p: ProfilesSetParams) -> RpcResult<()> {
        self.no_writes_in_safe_mode()?;
        super::rules::check_ac_only(&p.rules).map_err(|e| rpc_err(ErrorCode::Einval, e))?;
        let mut knobs = BTreeSet::new();
        for r in &p.rules {
            for k in r.set.knobs() {
                if !plugin.has(k.permission()) {
                    return Err(rpc_err(
                        ErrorCode::Eperm,
                        format!("rule `{}` sets `{k}`, which needs `{}`", r.id, k.permission().as_str()),
                    ));
                }
                knobs.insert(k);
            }
        }
        for k in &knobs {
            self.check_lease(*k, &plugin.id)?;
        }
        let snap = self.snapshot().await;
        let table = snap.table(&self.cfg.fs_root);
        let mut confirms: Vec<Confirmable> = Vec::new();
        for r in &p.rules {
            for k in r.set.knobs() {
                let Some(w) = Write::from_rule(&r.set, k)? else { continue };
                let route = snap.resolve(k).require(k)?;
                let c = self
                    .validate(&w, &route, table, &plugin.id, true)
                    .await
                    .map_err(|e| rpc_err(e.code, format!("rule `{}`: {}", r.id, e.message)))?;
                if let Some(c) = c {
                    let new = !confirms.iter().any(|x| x.knob() == c.knob());
                    if c.needs_confirm() && new && !confirm::remembered(&self.ctx, plugin, k) {
                        confirms.push(c);
                    }
                }
            }
        }
        for c in &confirms {
            self.ask_confirm(plugin, c).await?;
        }
        for k in &knobs {
            self.check_lease(*k, &plugin.id)?;
        }
        let dropped: Vec<Knob> = self
            .st()
            .leases
            .all()
            .into_iter()
            .filter(|(k, l)| l.plugin == plugin.id && l.via_rules && !knobs.contains(k))
            .map(|(k, _)| k)
            .collect();
        for k in dropped {
            self.end_lease(k, LeaseEnd::Rules).await;
        }
        {
            let mut st = self.st();
            for k in &knobs {
                st.leases.take(*k, &plugin.id, true);
            }
            if p.rules.is_empty() {
                st.file.rules.remove(&plugin.id);
            } else {
                st.file.rules.insert(plugin.id.clone(), p.rules.clone());
            }
            st.active.remove(&plugin.id);
        }
        self.save_file()?;
        for k in &knobs {
            self.ctx.emit(crate::events::Event::HardwareStateChanged { knob: *k });
        }
        self.apply_rules("rules changed").await;
        Ok(())
    }

    async fn profiles_clear(&self, plugin: &PluginId) -> RpcResult<()> {
        let held: Vec<Knob> = {
            let mut st = self.st();
            st.file.rules.remove(plugin);
            st.active.remove(plugin);
            st.leases.all().into_iter().filter(|(_, l)| &l.plugin == plugin && l.via_rules).map(|(k, _)| k).collect()
        };
        self.save_file()?;
        for k in held {
            self.end_lease(k, LeaseEnd::Rules).await;
        }
        Ok(())
    }

    // --- looks -----------------------------------------------------------------------------------

    async fn look_set(&self, plugin: &PluginCtx, id: &str) -> RpcResult<()> {
        let def = plugin
            .manifest
            .contributes
            .looks
            .iter()
            .find(|l| l.id == id)
            .cloned()
            .ok_or_else(|| rpc_err(ErrorCode::Einval, format!("`{id}` is not one of the plugin's looks")))?;
        let control = self.be().looks.control(&self.ctx.gamescope_env())?;
        let (pkg, dir, uid, pid, lid) =
            (plugin.package_dir.clone(), self.looks_dir(), self.ctx.uid(), plugin.id.clone(), def.id.clone());
        let path = tokio::task::spawn_blocking(move || looks::prepare(&pkg, &def.lut, &dir, uid, &pid, &lid))
            .await
            .map_err(|e| internal(e.to_string()))??;
        let host_ui = self.st().look.host_ui;
        if !host_ui {
            control.apply(&looks::look_for(&path)).await.rpc()?;
        }
        let prev = {
            let mut st = self.st();
            st.look.applied = !host_ui;
            st.look.active.replace(ActiveLook { plugin: plugin.id.clone(), id: id.to_owned(), path: path.clone() })
        };
        if let Some(p) = prev.filter(|p| p.path != path) {
            let _ = std::fs::remove_file(p.path);
        }
        Ok(())
    }
}

/// steamos-manager's `FanControl1` default: SteamOS's own fan control (`FanControlState` 1).
pub const SOM_FAN_DEFAULT: &str = "os";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params_map_to_writes() {
        let w = Write::from_params("system.boost.set", &json!({"mode": "manual", "watts": 40.0})).unwrap();
        assert_eq!(w, Write::Boost(BoostSet { mode: "manual".into(), watts: Some(40), offset_w: None }));
        let e = Write::from_params("system.boost.set", &json!({"mode": "manual", "watts": 40.5})).unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval, "no fractional watts, never rounded");
        assert_eq!(
            Write::from_params("system.socBalance.set", &json!({"balance": 3, "offset": 1})).unwrap(),
            Write::Soc(3, 1)
        );
        assert_eq!(Write::from_params("system.fan.set", &json!({"mode": "max"})).unwrap().knob(), Knob::Fan);
        for m in bathys_proto::caps::SYSTEM_SET_METHODS {
            if *m == "system.profiles.set" {
                continue;
            }
            assert!(Knob::of_set_method(m).is_some(), "{m}");
        }
        assert_eq!(knob_of_get("system.gpu.range.get"), Some(Knob::GpuRange));
        assert_eq!(knob_of_get("system.gpu.get"), Some(Knob::Gpu));
        assert_eq!(knob_of_get("system.hardware.get"), None);
        assert_eq!(knob_of_get("system.profiles.get"), None);
    }

    #[test]
    fn read_back_comparison() {
        assert!(Write::Tdp(10).applied(&json!({"watts": 10})));
        assert!(!Write::Tdp(10).applied(&json!({"watts": 11})));
        let g = Write::Gpu { level: "manual".into(), clock: Some(800) };
        assert!(g.applied(&json!({"level": "manual", "clockMhz": 800})));
        assert!(!g.applied(&json!({"level": "manual", "clockMhz": 900})));
        assert!(Write::Energy("performance".into()).applied(&json!({"profile": "performance", "held": true})));
        assert!(!Write::Energy("performance".into()).applied(&json!({"profile": "power-saver", "held": true})));
        assert!(Write::Energy("balanced".into()).applied(&json!({"profile": "balanced", "held": false})));
        let all: BTreeMap<String, String> = [("all".to_owned(), "power".to_owned())].into();
        assert!(Write::Epp(all.clone()).applied(&json!({"byType": {"p": "power", "e": "power"}})));
        assert!(!Write::Epp(all).applied(&json!({"byType": {"p": "power", "e": "performance"}})));
        let c = Write::CpuLimits(CpuLimitsSet {
            max_perf_pct: Some(60),
            min_perf_pct: None,
            core_type_max_mhz: Some([("p".into(), 3000)].into()),
        });
        assert!(c.applied(&json!({"maxPerfPct": 60, "minPerfPct": 9, "coreTypeMaxMhz": {"p": 3000, "e": 3800}})));
        assert!(!c.applied(&json!({"maxPerfPct": 60, "minPerfPct": 9, "coreTypeMaxMhz": {"p": 3100}})));
        let b = Write::Boost(BoostSet { mode: "follow".into(), watts: None, offset_w: Some(5) });
        assert!(b.applied(&json!({"mode": "follow", "watts": 52, "offsetW": 5})));
        assert!(!b.applied(&json!({"mode": "follow", "watts": 52, "offsetW": 0})));
    }
}
