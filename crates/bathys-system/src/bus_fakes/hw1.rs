// SPDX-License-Identifier: GPL-2.0-or-later
//! A fake Hw1 provider on D-Bus: every interface and member of `schemas/hw1.xml` (a test
//! compares its introspection with the file), backed by [`FakeHw1`] with the sender's
//! unique name as the caller, and the four steamos-manager remotes on the child object.
//! Errors carry the Hw1 error names; `Changed` is emitted after every change, and a
//! caller's leases end when its name leaves the bus.

// zbus generates undocumented signal helpers for the (private) interface structs.
#![allow(missing_docs)]

use std::collections::{BTreeMap, HashMap};

use futures_util::StreamExt;
use zbus::message::Header;
use zbus::names::ErrorName;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{fdo, Connection};

use crate::hw1::fake::{Fault, FaultResult};
use crate::hw1::{CpuLimitsSet, FakeHw1, BUS_NAME, PATH, REMOTES_PATH};

/// A Hw1 error reply.
#[derive(Debug)]
pub struct Hw1Err(Fault);

impl zbus::DBusError for Hw1Err {
    fn name(&self) -> ErrorName<'_> {
        ErrorName::from_static_str_unchecked(self.0.name)
    }

    fn description(&self) -> Option<&str> {
        Some(&self.0.message)
    }

    fn create_reply(&self, call: &Header<'_>) -> zbus::Result<zbus::message::Message> {
        zbus::message::Message::error(call, self.name())?.build(&(self.0.message.as_str(),))
    }
}

type Result<T> = std::result::Result<T, Hw1Err>;

fn r<T>(x: FaultResult<T>) -> Result<T> {
    x.map_err(Hw1Err)
}

fn sender(hdr: &Header<'_>) -> String {
    hdr.sender().map(|s| s.to_string()).unwrap_or_default()
}

async fn flush(fake: &FakeHw1, conn: &Connection) {
    let Ok(emitter) = SignalEmitter::new(conn, PATH) else {
        return;
    };
    for c in fake.take_changes() {
        let _ = Provider1::changed(&emitter, &c.knob, &c.reason).await;
    }
}

fn json_to_value(v: &serde_json::Value) -> Option<OwnedValue> {
    use serde_json::Value as J;
    let val: Value<'static> = match v {
        J::Bool(b) => Value::from(*b),
        J::Number(n) => Value::from(u32::try_from(n.as_u64()?).ok()?),
        J::String(s) => Value::from(s.clone()),
        J::Array(a) if a.iter().all(|x| x.is_string()) => Value::from(
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_string))
                .collect::<Vec<_>>(),
        ),
        J::Array(a) if a.len() == 2 && a.iter().all(|x| x.is_u64()) => Value::from((
            u32::try_from(a[0].as_u64()?).ok()?,
            u32::try_from(a[1].as_u64()?).ok()?,
        )),
        J::Object(m) => Value::from(
            m.iter()
                .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                .collect::<HashMap<String, String>>(),
        ),
        _ => return None,
    };
    OwnedValue::try_from(val).ok()
}

struct Provider1 {
    fake: FakeHw1,
}

#[zbus::interface(name = "io.github.featherwolf.Bathysphere.Hw1.Provider1")]
impl Provider1 {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn api_version(&self) -> u32 {
        self.fake.identity().0
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn provider_name(&self) -> String {
        self.fake.identity().1
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn provider_version(&self) -> String {
        self.fake.identity().2
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn device_id(&self) -> String {
        self.fake.identity().3
    }
    #[zbus(property)]
    async fn knobs(&self) -> Vec<String> {
        self.fake.knobs()
    }
    #[zbus(out_args("description"))]
    async fn describe(&self, knob: String) -> Result<HashMap<String, OwnedValue>> {
        let d = r(self.fake.describe_knob(&knob))?;
        let mut m = HashMap::new();
        let put = |m: &mut HashMap<String, OwnedValue>, k: &str, v: Value<'static>| {
            if let Ok(o) = OwnedValue::try_from(v) {
                m.insert(k.to_string(), o);
            }
        };
        put(&mut m, "available", Value::from(d.available));
        put(&mut m, "reason", Value::from(d.reason.clone()));
        put(&mut m, "overridden", Value::from(d.overridden));
        if let Some(u) = d.unit {
            put(&mut m, "unit", Value::from(u));
        }
        if let Some(x) = d.min {
            put(&mut m, "min", Value::from(x));
        }
        if let Some(x) = d.max {
            put(&mut m, "max", Value::from(x));
        }
        if let Some(v) = d.values {
            put(&mut m, "values", Value::from(v));
        }
        if let Some(l) = d.lease {
            put(&mut m, "lease", Value::from(l));
        }
        if let Some(s) = d.source {
            put(&mut m, "source", Value::from(s));
        }
        if let Some(p) = d.persistence {
            put(&mut m, "persistence", Value::from(p));
        }
        for (k, v) in [
            ("value", d.value),
            ("effective", d.effective),
            ("default", d.default),
        ] {
            if let Some(o) = v.as_ref().and_then(json_to_value) {
                m.insert(k.to_string(), o);
            }
        }
        Ok(m)
    }
    async fn release(
        &self,
        knobs: Vec<String>,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let out = r(self.fake.release_as(&sender(&hdr), &knobs));
        flush(&self.fake, conn).await;
        out
    }
    async fn take_control(
        &self,
        knobs: Vec<String>,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let out = r(self.fake.take_control_as(&sender(&hdr), &knobs));
        flush(&self.fake, conn).await;
        out
    }
    /// `Changed(knob, reason)`.
    #[zbus(signal)]
    async fn changed(emitter: &SignalEmitter<'_>, knob: &str, reason: &str) -> zbus::Result<()>;
}

struct PowerLimits1 {
    fake: FakeHw1,
}

#[zbus::interface(name = "io.github.featherwolf.Bathysphere.Hw1.PowerLimits1")]
impl PowerLimits1 {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_boost_modes(&self) -> Vec<String> {
        self.fake.boost_state().modes
    }
    #[zbus(property)]
    async fn boost_mode(&self) -> String {
        self.fake.boost_state().mode
    }
    #[zbus(property)]
    async fn boost_limit(&self) -> u32 {
        self.fake.boost_state().watts
    }
    #[zbus(property)]
    async fn boost_offset(&self) -> u32 {
        self.fake.boost_state().offset_w
    }
    #[zbus(property)]
    async fn effective_boost_limit(&self) -> u32 {
        self.fake.boost_state().effective
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn boost_limit_min(&self) -> u32 {
        self.fake.boost_state().min
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn boost_limit_max(&self) -> u32 {
        self.fake.boost_state().max
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn boost_offset_max(&self) -> u32 {
        self.fake.boost_state().offset_max
    }
    #[zbus(out_args("effective_w"))]
    async fn set_boost(
        &self,
        mode: String,
        limit_w: u32,
        offset_w: u32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<u32> {
        let out = r(self
            .fake
            .set_boost_as(&sender(&hdr), &mode, limit_w, offset_w));
        flush(&self.fake, conn).await;
        out
    }
}

struct CpuEnergy1 {
    fake: FakeHw1,
}

#[zbus::interface(name = "io.github.featherwolf.Bathysphere.Hw1.CpuEnergy1")]
impl CpuEnergy1 {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn core_types(&self) -> Vec<String> {
        self.fake.epp_state().types
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_energy_preferences(&self) -> Vec<String> {
        self.fake.epp_state().available
    }
    #[zbus(property)]
    async fn energy_preference(&self) -> HashMap<String, String> {
        self.fake.epp_state().by_type.into_iter().collect()
    }
    async fn set_energy_preference(
        &self,
        preferences: HashMap<String, String>,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let map: BTreeMap<String, String> = preferences.into_iter().collect();
        let out = r(self.fake.set_epp_as(&sender(&hdr), &map));
        flush(&self.fake, conn).await;
        out
    }
}

struct CpuLimits1 {
    fake: FakeHw1,
}

#[zbus::interface(name = "io.github.featherwolf.Bathysphere.Hw1.CpuLimits1")]
impl CpuLimits1 {
    #[zbus(property)]
    async fn max_perf_pct(&self) -> u32 {
        self.fake.cpu_limits_state().max_perf_pct
    }
    #[zbus(property)]
    async fn min_perf_pct(&self) -> u32 {
        self.fake.cpu_limits_state().min_perf_pct
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn max_perf_pct_min(&self) -> u32 {
        self.fake.cpu_limits_state().max_perf_pct_min
    }
    #[zbus(property)]
    async fn core_type_max_freq(&self) -> HashMap<String, u32> {
        self.fake
            .cpu_limits_state()
            .core_type_max_mhz
            .into_iter()
            .collect()
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn core_type_freq_range(&self) -> HashMap<String, (u32, u32)> {
        self.fake
            .cpu_limits_state()
            .core_type_range
            .into_iter()
            .map(|(k, [lo, hi])| (k, (lo, hi)))
            .collect()
    }
    async fn set_cpu_limits(
        &self,
        limits: HashMap<String, OwnedValue>,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let mut set = CpuLimitsSet::default();
        for (k, v) in limits {
            match k.as_str() {
                "max_perf_pct" => {
                    set.max_perf_pct = Some(
                        u32::try_from(v)
                            .map_err(|_| Hw1Err(Fault::invalid("max_perf_pct must be u")))?,
                    )
                }
                "min_perf_pct" => {
                    set.min_perf_pct = Some(
                        u32::try_from(v)
                            .map_err(|_| Hw1Err(Fault::invalid("min_perf_pct must be u")))?,
                    )
                }
                "core_type_max_freq" => {
                    let m: HashMap<String, u32> = HashMap::try_from(v)
                        .map_err(|_| Hw1Err(Fault::invalid("core_type_max_freq must be a{su}")))?;
                    set.core_type_max_mhz = Some(m.into_iter().collect());
                }
                other => return Err(Hw1Err(Fault::invalid(format!("unknown key {other:?}")))),
            }
        }
        let out = r(self.fake.set_cpu_limits_as(&sender(&hdr), &set));
        flush(&self.fake, conn).await;
        out
    }
}

struct SocBalance1 {
    fake: FakeHw1,
}

#[zbus::interface(name = "io.github.featherwolf.Bathysphere.Hw1.SocBalance1")]
impl SocBalance1 {
    #[zbus(property)]
    async fn balance(&self) -> u32 {
        self.fake.soc_state().balance
    }
    #[zbus(property)]
    async fn offset(&self) -> u32 {
        self.fake.soc_state().offset
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn balance_min(&self) -> u32 {
        self.fake.soc_state().balance_min
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn balance_max(&self) -> u32 {
        self.fake.soc_state().balance_max
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn offset_max(&self) -> u32 {
        self.fake.soc_state().offset_max
    }
    #[zbus(property)]
    async fn active(&self) -> bool {
        self.fake.soc_state().active
    }
    async fn set_soc_balance(
        &self,
        balance: u32,
        offset: u32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let out = r(self.fake.set_soc_as(&sender(&hdr), balance, offset));
        flush(&self.fake, conn).await;
        out
    }
}

struct GpuRange1 {
    fake: FakeHw1,
}

#[zbus::interface(name = "io.github.featherwolf.Bathysphere.Hw1.GpuRange1")]
impl GpuRange1 {
    #[zbus(property)]
    async fn auto_min_freq(&self) -> u32 {
        self.fake.gpu_range_state().min_mhz
    }
    #[zbus(property)]
    async fn auto_max_freq(&self) -> u32 {
        self.fake.gpu_range_state().max_mhz
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn freq_min(&self) -> u32 {
        self.fake.gpu_range_state().floor_mhz
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn freq_max(&self) -> u32 {
        self.fake.gpu_range_state().ceil_mhz
    }
    async fn set_auto_range(
        &self,
        min_mhz: u32,
        max_mhz: u32,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let out = r(self.fake.set_gpu_range_as(&sender(&hdr), min_mhz, max_mhz));
        flush(&self.fake, conn).await;
        out
    }
}

struct FanMode1 {
    fake: FakeHw1,
}

#[zbus::interface(name = "io.github.featherwolf.Bathysphere.Hw1.FanMode1")]
impl FanMode1 {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_fan_modes(&self) -> Vec<String> {
        self.fake.fan_state().modes
    }
    #[zbus(property)]
    async fn fan_mode(&self) -> String {
        self.fake.fan_state().mode
    }
    #[zbus(property)]
    async fn last_revert(&self) -> String {
        self.fake.fan_state().reverted.unwrap_or_default()
    }
    async fn set_fan_mode(
        &self,
        mode: String,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let out = r(self.fake.set_fan_as(&sender(&hdr), &mode));
        flush(&self.fake, conn).await;
        out
    }
}

struct BatteryChargeBehaviour1 {
    fake: FakeHw1,
}

#[zbus::interface(name = "io.github.featherwolf.Bathysphere.Hw1.BatteryChargeBehaviour1")]
impl BatteryChargeBehaviour1 {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_charge_behaviours(&self) -> Vec<String> {
        self.fake.charge_state().available
    }
    #[zbus(property)]
    async fn charge_behaviour(&self) -> String {
        self.fake.charge_state().value
    }
    async fn set_charge_behaviour(
        &self,
        behaviour: String,
        #[zbus(header)] hdr: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> Result<()> {
        let out = r(self.fake.set_charge_as(&sender(&hdr), &behaviour));
        flush(&self.fake, conn).await;
        out
    }
}

struct PackagePower1 {
    fake: FakeHw1,
}

#[zbus::interface(name = "io.github.featherwolf.Bathysphere.Hw1.PackagePower1")]
impl PackagePower1 {
    #[zbus(out_args("milliwatts", "window_ms"))]
    async fn sample(&self) -> Result<(u32, u32)> {
        let s = r(self.fake.sample())?;
        Ok((s.milliwatts, s.window_ms))
    }
}

// ---- the steamos-manager remotes ---------------------------------------------------

struct TdpLimit1 {
    fake: FakeHw1,
    limit: u32,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.TdpLimit1")]
impl TdpLimit1 {
    #[zbus(property)]
    async fn tdp_limit(&self) -> u32 {
        self.limit
    }
    #[zbus(property)]
    async fn set_tdp_limit(&mut self, limit: u32) -> fdo::Result<()> {
        if !(5..=35).contains(&limit) {
            return Err(fdo::Error::InvalidArgs(format!(
                "{limit} W outside [5, 35]"
            )));
        }
        self.limit = limit;
        self.fake.set_tdp(limit);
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

struct GpuPerformanceLevel1 {
    level: String,
    clock: u32,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.GpuPerformanceLevel1")]
impl GpuPerformanceLevel1 {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_gpu_performance_levels(&self) -> Vec<String> {
        vec!["auto".into(), "manual".into()]
    }
    #[zbus(property)]
    async fn gpu_performance_level(&self) -> String {
        self.level.clone()
    }
    #[zbus(property)]
    async fn set_gpu_performance_level(&mut self, level: String) -> fdo::Result<()> {
        if level != "auto" && level != "manual" {
            return Err(fdo::Error::InvalidArgs(format!("level {level:?}")));
        }
        self.level = level;
        Ok(())
    }
    #[zbus(property)]
    async fn manual_gpu_clock(&self) -> u32 {
        self.clock
    }
    #[zbus(property)]
    async fn set_manual_gpu_clock(&mut self, clock: u32) -> fdo::Result<()> {
        if !(100..=2300).contains(&clock) {
            return Err(fdo::Error::InvalidArgs(format!(
                "{clock} MHz outside [100, 2300]"
            )));
        }
        self.clock = clock;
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

struct GpuPowerProfile1 {
    profile: String,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.GpuPowerProfile1")]
impl GpuPowerProfile1 {
    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_gpu_power_profiles(&self) -> Vec<String> {
        vec!["base".into(), "power_saving".into()]
    }
    #[zbus(property)]
    async fn gpu_power_profile(&self) -> String {
        self.profile.clone()
    }
    #[zbus(property)]
    async fn set_gpu_power_profile(&mut self, profile: String) -> fdo::Result<()> {
        if profile != "base" && profile != "power_saving" {
            return Err(fdo::Error::InvalidArgs(format!("profile {profile:?}")));
        }
        self.profile = profile;
        Ok(())
    }
}

struct BatteryChargeLimit1 {
    threshold: i32,
}

#[zbus::interface(name = "com.steampowered.SteamOSManager1.BatteryChargeLimit1")]
impl BatteryChargeLimit1 {
    #[zbus(property)]
    async fn max_charge_level(&self) -> i32 {
        self.threshold
    }
    #[zbus(property)]
    async fn set_max_charge_level(&mut self, level: i32) -> fdo::Result<()> {
        let level = if level == -1 { 100 } else { level };
        if !(50..=100).contains(&level) {
            return Err(fdo::Error::InvalidArgs(format!(
                "{level}% outside [50, 100]"
            )));
        }
        self.threshold = level;
        Ok(())
    }
    #[zbus(property(emits_changed_signal = "const"))]
    async fn suggested_minimum_limit(&self) -> i32 {
        50
    }
}

/// The steamos-manager remote names served by [`serve`].
pub const REMOTE_NAMES: [&str; 4] = [
    "io.github.featherwolf.Bathysphere.Hw1.TdpLimit1",
    "io.github.featherwolf.Bathysphere.Hw1.GpuPerformanceLevel1",
    "io.github.featherwolf.Bathysphere.Hw1.GpuPowerProfile1",
    "io.github.featherwolf.Bathysphere.Hw1.BatteryChargeLimit1",
];

/// Serve `fake` on `conn`'s bus: the main name, the four remote names, every Hw1 interface
/// and the remotes. A caller's leases end when its name leaves the bus.
pub async fn serve(conn: &Connection, fake: FakeHw1) -> zbus::Result<()> {
    let s = conn.object_server();
    s.at(PATH, Provider1 { fake: fake.clone() }).await?;
    s.at(PATH, PowerLimits1 { fake: fake.clone() }).await?;
    s.at(PATH, CpuEnergy1 { fake: fake.clone() }).await?;
    s.at(PATH, CpuLimits1 { fake: fake.clone() }).await?;
    s.at(PATH, SocBalance1 { fake: fake.clone() }).await?;
    s.at(PATH, GpuRange1 { fake: fake.clone() }).await?;
    s.at(PATH, FanMode1 { fake: fake.clone() }).await?;
    s.at(PATH, BatteryChargeBehaviour1 { fake: fake.clone() })
        .await?;
    s.at(PATH, PackagePower1 { fake: fake.clone() }).await?;
    s.at(
        REMOTES_PATH,
        TdpLimit1 {
            fake: fake.clone(),
            limit: 25,
        },
    )
    .await?;
    s.at(
        REMOTES_PATH,
        GpuPerformanceLevel1 {
            level: "auto".into(),
            clock: 1200,
        },
    )
    .await?;
    s.at(
        REMOTES_PATH,
        GpuPowerProfile1 {
            profile: "base".into(),
        },
    )
    .await?;
    s.at(REMOTES_PATH, BatteryChargeLimit1 { threshold: 100 })
        .await?;
    conn.request_name(BUS_NAME).await?;
    for n in REMOTE_NAMES {
        conn.request_name(n).await?;
    }
    let conn2 = conn.clone();
    tokio::spawn(async move {
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&conn2).await else {
            return;
        };
        let Ok(mut changes) = dbus.receive_name_owner_changed().await else {
            return;
        };
        while let Some(sig) = changes.next().await {
            let Ok(args) = sig.args() else { continue };
            if args.name().starts_with(':') && args.new_owner().is_none() {
                fake.disconnect(args.name());
                flush(&fake, &conn2).await;
            }
        }
    });
    Ok(())
}
