// SPDX-License-Identifier: GPL-2.0-or-later
//! What M5 reports: `health.hardware` and `hardware.state` (§8.2, trusted clients: bus names and
//! plugin ids), `system.hardware.get` (§5.3, a plugin's view: owner `self`/`other`, the holder's
//! name), and the consent envelope (§4.1: the `hw.*` lines of each hardware permission on this device).
//!
//! What the hardware probes found wrong (a source that did not answer, the provider's problems,
//! bounds warnings where a provider range is wider than hostd's table, a failed seat0 check) is
//! `health.hardware.warnings`: the first 8, each cut to 300 characters
//! ([`bathys_proto::api::hardware_warnings`]); Home lists them. They no longer degrade
//! `layers.l0` (which stood in for the missing list): L0 is the whole layer, Steam's files and
//! gamescope included, and a hardware problem shows on the knobs and in this list instead.

use std::collections::BTreeMap;

use bathys_proto::api::{
    hardware_warnings, Backend as IfaceBackend, DaemonHealth, Grants, HardwareHealth, HardwareInterface,
    HardwareStateResult, HostKnob, PpdPresence, Presence, ProviderHealth,
};
use bathys_proto::consent::{ConsentLine, LineValue};
use bathys_proto::hardware::{Knob, Ownership};
use bathys_proto::rpc::broker::{HardwareState, KnobOwner, KnobStatus, ProviderInfo, ProviderState as PState};
use bathys_system::health::{hardware_health, HealthSources};
use bathys_system::hw1::ProviderState;

use super::confirm::fan_words;
use super::knobs::{charge_bounds, tdp_bounds, Route, Snapshot};
use super::service::Core;
use crate::types::{Permission, PluginCtx};

fn pstate(s: ProviderState) -> PState {
    match s {
        ProviderState::Ok => PState::Ok,
        ProviderState::Unrecognised => PState::Unrecognised,
        ProviderState::Revoked => PState::Revoked,
        ProviderState::Disabled => PState::Disabled,
        ProviderState::GrantsMissing => PState::GrantsMissing,
    }
}

/// `health.hardware.provider` / `hardware.state.provider` from a snapshot.
pub fn provider_health(snap: &Snapshot) -> Option<ProviderHealth> {
    let p = &snap.hw1;
    let state = snap.hw1_state?;
    let missing = p.unavailable.values().filter(|r| *r == "grants").count();
    let grants = if missing == 0 {
        Grants::Ok
    } else if p.knobs.is_empty() {
        Grants::Missing
    } else {
        Grants::Partial
    };
    Some(ProviderHealth {
        bus_name: p.unique_name.clone().unwrap_or_default(),
        name: p.provider_name.clone().unwrap_or_default(),
        version: p.provider_version.clone().unwrap_or_default(),
        api: p.api_version.map(|a| a.to_string()).unwrap_or_default(),
        device: p.device_id.clone().unwrap_or_default(),
        state: pstate(state),
        grants,
    })
}

/// The bus name hostd's connection to a backend has (the lease owner a backend sees).
fn own_name(core: &Core, route: &Route) -> String {
    let be = core.be();
    let conn = match route {
        Route::Som(_) => be.session.as_ref(),
        Route::Energy(_) | Route::Hw1 => be.system.as_ref(),
    };
    conn.and_then(|c| c.unique_name().map(|n| n.to_string())).unwrap_or_else(|| "bathys-hostd".to_owned())
}

struct KnobFacts {
    knob: Knob,
    backend: String,
    route: Option<Route>,
    reason: Option<String>,
    holder: Option<crate::types::PluginId>,
    foreign_lease: Option<String>,
    overridden: bool,
    read_back: Option<bathys_proto::rpc::broker::ReadBack>,
    co_writers: Vec<String>,
}

async fn facts(core: &Core, snap: &Snapshot) -> Vec<KnobFacts> {
    let be = core.be();
    let mut out = Vec::new();
    for k in Knob::ALL {
        let res = snap.resolve(k);
        let (mut overridden, mut foreign_lease) = (false, None);
        if res.route == Some(Route::Hw1) && k.is_leased() {
            if let Ok(d) = be.hw1.describe(k.as_str()).await {
                overridden = d.overridden;
                let ours = be.system.as_ref().and_then(|c| c.unique_name().map(|n| n.to_string()));
                foreign_lease = d.lease.filter(|l| {
                    !l.is_empty() && Some(l) != ours.as_ref() && l != bathys_system::hw1::fake::HOSTD_CALLER
                });
            }
        }
        let st = core.st();
        out.push(KnobFacts {
            knob: k,
            backend: res.backend.clone(),
            route: res.route.clone(),
            reason: res.reason.clone(),
            holder: st.leases.holder(k).cloned(),
            foreign_lease,
            overridden: overridden || st.overridden.contains(&k),
            read_back: st.read_back.get(&k).copied(),
            co_writers: super::conflicts::co_writers(k, &st.conflicts),
        });
    }
    out
}

async fn host_knobs(core: &Core, snap: &Snapshot) -> Vec<HostKnob> {
    facts(core, snap)
        .await
        .into_iter()
        .map(|f| {
            let owner = match f.knob.ownership() {
                Ownership::Steam => "steam".to_owned(),
                Ownership::ReadOnly => "none".to_owned(),
                Ownership::Lease => match (&f.holder, &f.route, &f.foreign_lease) {
                    (Some(_), Some(r), _) => own_name(core, r),
                    (_, _, Some(other)) => other.clone(),
                    _ => "none".to_owned(),
                },
            };
            HostKnob {
                knob: f.knob,
                backend: f.backend,
                owner,
                lease: f.holder,
                co_writers: f.co_writers,
                overridden: f.overridden,
                last_read_back: f.read_back,
            }
        })
        .collect()
}

/// `hardware.state`.
pub async fn state(core: &Core) -> HardwareStateResult {
    let snap = core.snapshot().await;
    HardwareStateResult { provider: provider_health(&snap), knobs: host_knobs(core, &snap).await }
}

/// `system.hardware.get` for `plugin`.
pub async fn plugin_view(core: &Core, plugin: &PluginCtx) -> HardwareState {
    let snap = core.snapshot().await;
    let provider = snap.hw1_state.map(|s| ProviderInfo {
        name: snap.hw1.provider_name.clone().unwrap_or_default(),
        version: snap.hw1.provider_version.clone().unwrap_or_default(),
        device: snap.hw1.device_id.clone().unwrap_or_default(),
        api: snap.hw1.api_version.map(|a| a.to_string()).unwrap_or_default(),
        state: pstate(s),
    });
    let knobs = facts(core, &snap)
        .await
        .into_iter()
        .map(|f| {
            let owner = match f.knob.ownership() {
                Ownership::Steam => KnobOwner::Steam,
                Ownership::ReadOnly => KnobOwner::None,
                Ownership::Lease => match &f.holder {
                    Some(h) if *h == plugin.id => KnobOwner::Myself,
                    Some(_) => KnobOwner::Other,
                    None if f.foreign_lease.is_some() => KnobOwner::Other,
                    None => KnobOwner::None,
                },
            };
            KnobStatus {
                knob: f.knob,
                backend: f.backend,
                available: f.route.is_some(),
                owner,
                lease: f.holder.as_ref().filter(|_| f.knob.is_leased()).map(|h| core.plugin_name(h)),
                overridden: f.overridden,
                last_read_back: f.read_back,
                reason: f.reason,
            }
        })
        .collect();
    HardwareState { provider, knobs }
}

/// `health.hardware`.
pub async fn health(core: &Core) -> HardwareHealth {
    let be = core.be();
    let proc_root = core.cfg.fs_root.join("proc");
    let revoked = |n: &str, v: &str| core.revocations.is_revoked(n, v);
    let sys = hardware_health(HealthSources {
        steamos_manager: &*be.som,
        energy: &*be.energy,
        hw1: &*be.hw1,
        logind: be.logind.as_ref(),
        system: be.system.as_ref(),
        uid: core.ctx.uid(),
        proc_root: &proc_root,
        is_revoked: &revoked,
    })
    .await;
    let snap = core.snapshot().await;
    let ppd_unauthorized = core.st().ppd_unauthorized;
    HardwareHealth {
        steamos_manager: if sys.steamos_manager == "present" { Presence::Present } else { Presence::Absent },
        interfaces: sys
            .interfaces
            .iter()
            .map(|i| HardwareInterface {
                name: i.name.clone(),
                backend: if i.backend == "remote" { IfaceBackend::Remote } else { IfaceBackend::Local },
                owner: i.owner.clone(),
            })
            .collect(),
        ppd: if sys.ppd != "present" {
            PpdPresence::Absent
        } else if ppd_unauthorized {
            PpdPresence::Unauthorized
        } else {
            PpdPresence::Present
        },
        provider: provider_health(&snap),
        daemons: sys
            .daemons
            .iter()
            .map(|d| DaemonHealth { name: d.name.clone(), present: d.present, authenticated: d.authenticated })
            .collect(),
        knobs: host_knobs(core, &snap).await,
        warnings: hardware_warnings(&sys.warnings),
    }
}

/// This device's envelope per hardware permission (§4.1), cached for consent prompts: the `hw.*` lines of each
/// permission this device serves; `system.profiles` has none (its own line says it all), and a permission this
/// device cannot serve has no entry (`hw.none`).
pub async fn envelope(core: &Core, snap: &Snapshot) -> BTreeMap<Permission, Vec<ConsentLine>> {
    let be = core.be();
    let table = snap.table(&core.cfg.fs_root);
    let on = |k: Knob| snap.resolve(k).route.is_some();
    let n = |x: &dyn std::fmt::Display| LineValue::Text(x.to_string());
    let mut perf = Vec::new();
    if on(Knob::Tdp) {
        if let Ok(t) = be.som.tdp().await {
            if let Ok((lo, hi)) = tdp_bounds(t.min, t.max, table) {
                perf.push(ConsentLine::new("hw.tdp", [("min", n(&lo)), ("max", n(&hi))]));
            }
        }
    }
    if on(Knob::Gpu) {
        if let Ok(g) = be.som.gpu().await {
            perf.push(ConsentLine::new("hw.gpu.level", [("levels", LineValue::List(g.levels))]));
            if let (Some(lo), Some(hi)) = (g.min, g.max) {
                perf.push(ConsentLine::new("hw.gpu.clock", [("min", n(&lo)), ("max", n(&hi))]));
            }
        }
    }
    if on(Knob::GpuPowerProfile) {
        perf.push(ConsentLine::new("hw.gpu.profile", []));
    }
    if on(Knob::Profile) {
        if let Ok(p) = be.som.profile().await {
            perf.push(ConsentLine::new("hw.profile", [("profiles", LineValue::List(p.available))]));
        }
    }
    if on(Knob::CpuBoost) {
        perf.push(ConsentLine::new("hw.cpuBoost", []));
    }
    if on(Knob::Governor) {
        perf.push(ConsentLine::new("hw.governor", []));
    }
    if on(Knob::Energy) {
        perf.push(ConsentLine::new("hw.energy", []));
    }
    if on(Knob::Boost) {
        if let Ok(b) = be.hw1.boost().await {
            perf.push(ConsentLine::new("hw.boost", [("max", n(&b.max))]));
        }
    }
    let mut adv = Vec::new();
    if on(Knob::Epp) {
        adv.push(ConsentLine::new("hw.epp", []));
    }
    if on(Knob::CpuLimits) {
        if let Ok(c) = be.hw1.cpu_limits().await {
            let cap = table.map_or(50, |t| t.min_perf_pct_ac_only_max).min(50);
            adv.push(ConsentLine::new("hw.cpuLimits", [("min", n(&c.max_perf_pct_min.max(30))), ("max", n(&cap))]));
        }
    }
    if on(Knob::SocBalance) {
        if let Ok(s) = be.hw1.soc_balance().await {
            adv.push(ConsentLine::new("hw.socBalance", [("min", n(&s.balance_min)), ("max", n(&s.balance_max))]));
        }
    }
    if on(Knob::GpuRange) {
        if let Ok(g) = be.hw1.gpu_range().await {
            adv.push(ConsentLine::new("hw.gpuRange", [("min", n(&g.floor_mhz)), ("max", n(&g.ceil_mhz))]));
        }
    }
    if on(Knob::PackagePower) {
        adv.push(ConsentLine::new("hw.packageW", []));
    }
    let mut battery = Vec::new();
    if on(Knob::ChargeLimit) {
        if let Ok(c) = be.som.charge_limit().await {
            if let Ok((lo, hi)) = charge_bounds(c.min, c.max, table) {
                battery.push(ConsentLine::new("hw.chargeLimit", [("min", n(&lo)), ("max", n(&hi))]));
            }
        }
    }
    if on(Knob::ChargeBehaviour) {
        battery.push(ConsentLine::new("hw.chargeBehaviour", []));
    }
    let mut fan = Vec::new();
    match snap.resolve(Knob::Fan).route {
        Some(Route::Som(_)) => fan.push(ConsentLine::new("hw.fan.control", [])),
        Some(_) => {
            if let Ok(f) = be.hw1.fan().await {
                let temp = table.map(|t| format!("at {} °C, ", t.fan_revert_c)).unwrap_or_default();
                let modes = LineValue::List(f.modes.iter().map(|m| fan_words(m)).collect());
                fan.push(ConsentLine::new(
                    "hw.fan",
                    [("modes", modes), ("when", n(&format!("{temp}before sleep and when the plugin stops")))],
                ));
            }
        }
        None => {}
    }
    let rules_possible = [
        Knob::Boost,
        Knob::Energy,
        Knob::Epp,
        Knob::CpuLimits,
        Knob::SocBalance,
        Knob::GpuRange,
        Knob::Fan,
        Knob::ChargeBehaviour,
    ]
    .into_iter()
    .any(on);
    let mut out: BTreeMap<Permission, Vec<ConsentLine>> = [
        (Permission::SystemPerformance, perf),
        (Permission::SystemPowerAdvanced, adv),
        (Permission::SystemBattery, battery),
        (Permission::SystemFan, fan),
    ]
    .into_iter()
    .filter(|(_, lines)| !lines.is_empty())
    .collect();
    if rules_possible {
        out.insert(Permission::SystemProfiles, Vec::new());
    }
    out
}
