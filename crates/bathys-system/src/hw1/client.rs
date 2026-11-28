// SPDX-License-Identifier: GPL-2.0-or-later
//! The real Hw1 client (zbus 5, system bus).

use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures_util::stream::BoxStream;
use futures_util::StreamExt;
use zbus::names::BusName;
use zbus::proxy::CacheProperties;
use zbus::zvariant::{OwnedValue, Value};
use zbus::Connection;

use super::schema::{check_interface, check_introspection};
use super::{
    boost_args, boost_bounds, check_cpu_limits, check_epp, check_gpu_range, check_soc,
    cpu_limits_bounds, filter_charge_behaviours, filter_fan_modes, identity_problems, iface,
    map_error, soc_bounds, BoostSet, BoostState, Change, ChargeBehaviourState, CpuLimitsSet,
    CpuLimitsState, EppState, FanState, GpuRangeState, Hw1Control, Hw1Probe, KnobDescription,
    PackagePower, RemoteName, SocBalanceState, BUS_NAME, CHANGE_REASONS, KNOBS, PATH, REMOTES_PATH,
};
use crate::error::{Error, Result};
use crate::hw_bounds::{self, DeviceBounds};

#[zbus::proxy(
    interface = "io.github.featherwolf.Bathysphere.Hw1.Provider1",
    default_service = "io.github.featherwolf.Bathysphere.Hw1",
    default_path = "/io/github/featherwolf/Bathysphere/Hw1"
)]
trait Provider1 {
    #[zbus(property)]
    fn api_version(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn provider_name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn provider_version(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn device_id(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn knobs(&self) -> zbus::Result<Vec<String>>;
    fn describe(&self, knob: &str) -> zbus::Result<HashMap<String, OwnedValue>>;
    fn release(&self, knobs: &[&str]) -> zbus::Result<()>;
    fn take_control(&self, knobs: &[&str]) -> zbus::Result<()>;
    #[zbus(signal)]
    fn changed(&self, knob: &str, reason: &str) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "io.github.featherwolf.Bathysphere.Hw1.PowerLimits1",
    default_service = "io.github.featherwolf.Bathysphere.Hw1",
    default_path = "/io/github/featherwolf/Bathysphere/Hw1"
)]
trait PowerLimits1 {
    #[zbus(property)]
    fn available_boost_modes(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn boost_mode(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn boost_limit(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn boost_offset(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn effective_boost_limit(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn boost_limit_min(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn boost_limit_max(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn boost_offset_max(&self) -> zbus::Result<u32>;
    fn set_boost(&self, mode: &str, limit_w: u32, offset_w: u32) -> zbus::Result<u32>;
}

#[zbus::proxy(
    interface = "io.github.featherwolf.Bathysphere.Hw1.CpuEnergy1",
    default_service = "io.github.featherwolf.Bathysphere.Hw1",
    default_path = "/io/github/featherwolf/Bathysphere/Hw1"
)]
trait CpuEnergy1 {
    #[zbus(property)]
    fn core_types(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn available_energy_preferences(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn energy_preference(&self) -> zbus::Result<HashMap<String, String>>;
    fn set_energy_preference(&self, preferences: HashMap<&str, &str>) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "io.github.featherwolf.Bathysphere.Hw1.CpuLimits1",
    default_service = "io.github.featherwolf.Bathysphere.Hw1",
    default_path = "/io/github/featherwolf/Bathysphere/Hw1"
)]
trait CpuLimits1 {
    #[zbus(property)]
    fn max_perf_pct(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn min_perf_pct(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn max_perf_pct_min(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn core_type_max_freq(&self) -> zbus::Result<HashMap<String, u32>>;
    #[zbus(property)]
    fn core_type_freq_range(&self) -> zbus::Result<HashMap<String, (u32, u32)>>;
    fn set_cpu_limits(&self, limits: HashMap<&str, Value<'_>>) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "io.github.featherwolf.Bathysphere.Hw1.SocBalance1",
    default_service = "io.github.featherwolf.Bathysphere.Hw1",
    default_path = "/io/github/featherwolf/Bathysphere/Hw1"
)]
trait SocBalance1 {
    #[zbus(property)]
    fn balance(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn offset(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn balance_min(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn balance_max(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn offset_max(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn active(&self) -> zbus::Result<bool>;
    fn set_soc_balance(&self, balance: u32, offset: u32) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "io.github.featherwolf.Bathysphere.Hw1.GpuRange1",
    default_service = "io.github.featherwolf.Bathysphere.Hw1",
    default_path = "/io/github/featherwolf/Bathysphere/Hw1"
)]
trait GpuRange1 {
    #[zbus(property)]
    fn auto_min_freq(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn auto_max_freq(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn freq_min(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn freq_max(&self) -> zbus::Result<u32>;
    fn set_auto_range(&self, min_mhz: u32, max_mhz: u32) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "io.github.featherwolf.Bathysphere.Hw1.FanMode1",
    default_service = "io.github.featherwolf.Bathysphere.Hw1",
    default_path = "/io/github/featherwolf/Bathysphere/Hw1"
)]
trait FanMode1 {
    #[zbus(property)]
    fn available_fan_modes(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn fan_mode(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn last_revert(&self) -> zbus::Result<String>;
    fn set_fan_mode(&self, mode: &str) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "io.github.featherwolf.Bathysphere.Hw1.BatteryChargeBehaviour1",
    default_service = "io.github.featherwolf.Bathysphere.Hw1",
    default_path = "/io/github/featherwolf/Bathysphere/Hw1"
)]
trait BatteryChargeBehaviour1 {
    #[zbus(property)]
    fn available_charge_behaviours(&self) -> zbus::Result<Vec<String>>;
    #[zbus(property)]
    fn charge_behaviour(&self) -> zbus::Result<String>;
    fn set_charge_behaviour(&self, behaviour: &str) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "io.github.featherwolf.Bathysphere.Hw1.PackagePower1",
    default_service = "io.github.featherwolf.Bathysphere.Hw1",
    default_path = "/io/github/featherwolf/Bathysphere/Hw1"
)]
trait PackagePower1 {
    fn sample(&self) -> zbus::Result<(u32, u32)>;
}

/// Default per-call timeout (a provider's read-back of a GPU write may retry for ~1 s).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// The revocation predicate: `(ProviderName, ProviderVersion) -> revoked`.
pub type RevocationCheck = Arc<dyn Fn(&str, &str) -> bool + Send + Sync>;

/// Hw1 provider client on the system bus. Cheap to clone; nothing is cached.
#[derive(Clone)]
pub struct Hw1Client {
    conn: Connection,
    timeout: Duration,
    destination: String,
    revoked: RevocationCheck,
}

impl std::fmt::Debug for Hw1Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hw1Client")
            .field("destination", &self.destination)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// A provider's identity, recognised by hostd.
struct Recognised {
    table: &'static DeviceBounds,
}

/// Convert a D-Bus value to JSON for `Describe` values whose type depends on the knob.
pub(crate) fn value_to_json(v: &Value<'_>) -> serde_json::Value {
    use serde_json::Value as J;
    match v {
        Value::U8(x) => J::from(*x),
        Value::Bool(x) => J::from(*x),
        Value::I16(x) => J::from(*x),
        Value::U16(x) => J::from(*x),
        Value::I32(x) => J::from(*x),
        Value::U32(x) => J::from(*x),
        Value::I64(x) => J::from(*x),
        Value::U64(x) => J::from(*x),
        Value::F64(x) => J::from(*x),
        Value::Str(s) => J::from(s.as_str()),
        Value::Signature(s) => J::from(s.to_string()),
        Value::ObjectPath(p) => J::from(p.as_str()),
        Value::Value(inner) => value_to_json(inner),
        Value::Array(a) => J::Array(a.iter().map(value_to_json).collect()),
        Value::Dict(d) => J::Object(
            d.iter()
                .map(|(k, v)| {
                    let key = match value_to_json(k) {
                        J::String(s) => s,
                        other => other.to_string(),
                    };
                    (key, value_to_json(v))
                })
                .collect(),
        ),
        Value::Structure(s) => J::Array(s.fields().iter().map(value_to_json).collect()),
        Value::Fd(_) => J::Null,
    }
}

fn description_from(map: &HashMap<String, OwnedValue>) -> KnobDescription {
    let get = |k: &str| map.get(k).map(|v| value_to_json(v));
    let s = |k: &str| get(k).and_then(|v| v.as_str().map(str::to_string));
    let u = |k: &str| {
        get(k)
            .and_then(|v| v.as_u64())
            .and_then(|x| u32::try_from(x).ok())
    };
    let b = |k: &str| get(k).and_then(|v| v.as_bool());
    KnobDescription {
        available: b("available").unwrap_or(false),
        reason: s("reason").unwrap_or_default(),
        unit: s("unit"),
        min: u("min"),
        max: u("max"),
        values: get("values").and_then(|v| {
            v.as_array().map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
        }),
        value: get("value"),
        effective: get("effective"),
        default: get("default"),
        lease: s("lease"),
        overridden: b("overridden").unwrap_or(false),
        source: s("source"),
        persistence: s("persistence"),
    }
}

impl Hw1Client {
    /// Connect to the system bus.
    pub async fn connect() -> Result<Self> {
        Ok(Self::with_connection(Connection::system().await?))
    }

    /// Use an existing connection (tests use a private bus). The provider ties leases to
    /// this connection's unique name.
    pub fn with_connection(conn: Connection) -> Self {
        Hw1Client {
            conn,
            timeout: DEFAULT_TIMEOUT,
            destination: BUS_NAME.to_string(),
            revoked: Arc::new(|_, _| false),
        }
    }

    /// Change the per-call timeout (default 5 s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Treat `(ProviderName, ProviderVersion)` pairs for which `check` is true as revoked
    /// (the catalog's `revocations.json` `providers` and hostd's shipped table).
    pub fn with_revocation(mut self, check: RevocationCheck) -> Self {
        self.revoked = check;
        self
    }

    /// The connection in use.
    pub fn connection(&self) -> &Connection {
        &self.conn
    }

    async fn timed<T>(&self, what: &str, fut: impl Future<Output = zbus::Result<T>>) -> Result<T> {
        match tokio::time::timeout(self.timeout, fut).await {
            Ok(r) => r.map_err(map_error),
            Err(_) => Err(Error::Timeout(format!("Hw1 provider: {what}"))),
        }
    }

    async fn proxy<'a, P>(&'a self) -> Result<P>
    where
        P: From<zbus::Proxy<'a>> + zbus::proxy::Defaults + 'a,
    {
        let b = zbus::proxy::Builder::<P>::new(&self.conn)
            .destination(self.destination.as_str())?
            .path(PATH)?
            .cache_properties(CacheProperties::No);
        self.timed("proxy", b.build()).await
    }

    async fn owner(&self, name: &str) -> Result<Option<String>> {
        let dbus = self
            .timed("bus proxy", zbus::fdo::DBusProxy::new(&self.conn))
            .await?;
        let bus_name = BusName::try_from(name).map_err(|e| Error::DBus(e.to_string()))?;
        match tokio::time::timeout(self.timeout, dbus.get_name_owner(bus_name)).await {
            Ok(Ok(o)) => Ok(Some(o.to_string())),
            Ok(Err(zbus::fdo::Error::NameHasNoOwner(_))) => Ok(None),
            Ok(Err(e)) => Err(Error::from(e)),
            Err(_) => Err(Error::Timeout(format!("GetNameOwner {name}"))),
        }
    }

    async fn introspect(&self, path: &str) -> Result<String> {
        let p = zbus::fdo::IntrospectableProxy::builder(&self.conn)
            .destination(self.destination.as_str())?
            .path(path)?
            .cache_properties(CacheProperties::No);
        let p = self.timed("proxy", p.build()).await?;
        self.timed("Introspect", async {
            p.introspect().await.map_err(zbus::Error::from)
        })
        .await
    }

    /// Every call: the provider is there, recognised, and `iface` matches the schema.
    async fn require(&self, interface: &str) -> Result<Recognised> {
        if self.owner(&self.destination).await?.is_none() {
            return Err(Error::unsupported("Hw1 provider not installed"));
        }
        let xml = self.introspect(PATH).await?;
        for name in [iface::PROVIDER1, interface] {
            let check = check_interface(&xml, name)
                .ok_or_else(|| Error::unsupported(format!("{name} is not a Hw1 interface")))?;
            if !check.present {
                return Err(Error::unsupported(format!(
                    "the provider does not export {name}"
                )));
            }
            if !check.problems.is_empty() {
                return Err(Error::unsupported(format!(
                    "unrecognised provider: {name} does not match schemas/hw1.xml ({})",
                    check.problems.join("; ")
                )));
            }
        }
        let p: Provider1Proxy<'_> = self.proxy().await?;
        let api = self.timed("ApiVersion", p.api_version()).await.ok();
        let name = self.timed("ProviderName", p.provider_name()).await.ok();
        let version = self
            .timed("ProviderVersion", p.provider_version())
            .await
            .ok();
        let device = self.timed("DeviceId", p.device_id()).await.ok();
        let problems =
            identity_problems(api, name.as_deref(), version.as_deref(), device.as_deref());
        if !problems.is_empty() {
            return Err(Error::unsupported(format!(
                "unrecognised provider: {}",
                problems.join("; ")
            )));
        }
        let (name, version, device) = (
            name.unwrap_or_default(),
            version.unwrap_or_default(),
            device.unwrap_or_default(),
        );
        if (self.revoked)(&name, &version) {
            return Err(Error::unsupported(format!(
                "revoked provider {name} {version}"
            )));
        }
        let table = hw_bounds::by_id(&device)
            .ok_or_else(|| Error::unsupported(format!("unrecognised device {device}")))?;
        Ok(Recognised { table })
    }

    /// `Provider1.Changed` as a stream (unknown reasons become `set`), subscribed before
    /// this returns.
    pub async fn changes(&self) -> Result<BoxStream<'static, Change>> {
        let p = zbus::proxy::Builder::<Provider1Proxy<'static>>::new(&self.conn)
            .destination(self.destination.clone())?
            .path(PATH)?
            .cache_properties(CacheProperties::No);
        let p = self.timed("proxy", p.build()).await?;
        let stream = self.timed("subscribe Changed", p.receive_changed()).await?;
        Ok(stream
            .filter_map(|sig| async move {
                let args = sig.args().ok()?;
                let reason = if CHANGE_REASONS.contains(&args.reason) {
                    args.reason.to_string()
                } else {
                    "set".to_string()
                };
                Some(Change {
                    knob: args.knob.to_string(),
                    reason,
                })
            })
            .boxed())
    }

    async fn boost_state(&self, t: &DeviceBounds) -> Result<(BoostState, PowerLimits1Proxy<'_>)> {
        let p: PowerLimits1Proxy<'_> = self.proxy().await?;
        let mut st = BoostState {
            mode: self.timed("BoostMode", p.boost_mode()).await?,
            modes: self
                .timed("AvailableBoostModes", p.available_boost_modes())
                .await?,
            watts: self.timed("BoostLimit", p.boost_limit()).await?,
            offset_w: self.timed("BoostOffset", p.boost_offset()).await?,
            min: self.timed("BoostLimitMin", p.boost_limit_min()).await?,
            max: self.timed("BoostLimitMax", p.boost_limit_max()).await?,
            offset_max: self.timed("BoostOffsetMax", p.boost_offset_max()).await?,
            effective: self
                .timed("EffectiveBoostLimit", p.effective_boost_limit())
                .await?,
        };
        boost_bounds(&mut st, Some(t));
        Ok((st, p))
    }

    async fn epp_state(&self) -> Result<(EppState, CpuEnergy1Proxy<'_>)> {
        let p: CpuEnergy1Proxy<'_> = self.proxy().await?;
        let st = EppState {
            by_type: self
                .timed("EnergyPreference", p.energy_preference())
                .await?
                .into_iter()
                .collect(),
            types: self.timed("CoreTypes", p.core_types()).await?,
            available: self
                .timed(
                    "AvailableEnergyPreferences",
                    p.available_energy_preferences(),
                )
                .await?,
        };
        Ok((st, p))
    }

    async fn cpu_limits_state(
        &self,
        t: &DeviceBounds,
    ) -> Result<(CpuLimitsState, CpuLimits1Proxy<'_>)> {
        let p: CpuLimits1Proxy<'_> = self.proxy().await?;
        let mut st = CpuLimitsState {
            max_perf_pct: self.timed("MaxPerfPct", p.max_perf_pct()).await?,
            min_perf_pct: self.timed("MinPerfPct", p.min_perf_pct()).await?,
            max_perf_pct_min: self.timed("MaxPerfPctMin", p.max_perf_pct_min()).await?,
            core_type_max_mhz: self
                .timed("CoreTypeMaxFreq", p.core_type_max_freq())
                .await?
                .into_iter()
                .collect(),
            core_type_range: self
                .timed("CoreTypeFreqRange", p.core_type_freq_range())
                .await?
                .into_iter()
                .map(|(k, (lo, hi))| (k, [lo, hi]))
                .collect(),
        };
        cpu_limits_bounds(&mut st, Some(t));
        Ok((st, p))
    }

    async fn soc_state(&self, t: &DeviceBounds) -> Result<(SocBalanceState, SocBalance1Proxy<'_>)> {
        let p: SocBalance1Proxy<'_> = self.proxy().await?;
        let mut st = SocBalanceState {
            balance: self.timed("Balance", p.balance()).await?,
            offset: self.timed("Offset", p.offset()).await?,
            balance_min: self.timed("BalanceMin", p.balance_min()).await?,
            balance_max: self.timed("BalanceMax", p.balance_max()).await?,
            offset_max: self.timed("OffsetMax", p.offset_max()).await?,
            active: self.timed("Active", p.active()).await?,
        };
        soc_bounds(&mut st, Some(t));
        Ok((st, p))
    }

    async fn gpu_range_state(&self) -> Result<(GpuRangeState, GpuRange1Proxy<'_>)> {
        let p: GpuRange1Proxy<'_> = self.proxy().await?;
        let st = GpuRangeState {
            min_mhz: self.timed("AutoMinFreq", p.auto_min_freq()).await?,
            max_mhz: self.timed("AutoMaxFreq", p.auto_max_freq()).await?,
            floor_mhz: self.timed("FreqMin", p.freq_min()).await?,
            ceil_mhz: self.timed("FreqMax", p.freq_max()).await?,
        };
        Ok((st, p))
    }

    async fn fan_state(&self, t: &DeviceBounds) -> Result<(FanState, FanMode1Proxy<'_>)> {
        let p: FanMode1Proxy<'_> = self.proxy().await?;
        let revert = self.timed("LastRevert", p.last_revert()).await?;
        let st = FanState {
            mode: self.timed("FanMode", p.fan_mode()).await?,
            modes: filter_fan_modes(
                self.timed("AvailableFanModes", p.available_fan_modes())
                    .await?,
                Some(t),
            ),
            reverted: (!revert.is_empty()).then_some(revert),
        };
        Ok((st, p))
    }

    async fn charge_state(
        &self,
        t: &DeviceBounds,
    ) -> Result<(ChargeBehaviourState, BatteryChargeBehaviour1Proxy<'_>)> {
        let p: BatteryChargeBehaviour1Proxy<'_> = self.proxy().await?;
        let st = ChargeBehaviourState {
            value: self.timed("ChargeBehaviour", p.charge_behaviour()).await?,
            available: filter_charge_behaviours(
                self.timed("AvailableChargeBehaviours", p.available_charge_behaviours())
                    .await?,
                Some(t),
            ),
        };
        Ok((st, p))
    }
}

#[async_trait]
impl Hw1Control for Hw1Client {
    async fn probe(&self) -> Result<Hw1Probe> {
        let Some(unique) = self.owner(&self.destination).await? else {
            return Ok(Hw1Probe::default());
        };
        let mut probe = Hw1Probe {
            present: true,
            unique_name: Some(unique.clone()),
            ..Default::default()
        };
        let main = self.introspect(PATH).await.unwrap_or_default();
        let child = self.introspect(REMOTES_PATH).await.ok();
        probe.interfaces = check_introspection(&main, child.as_deref());
        for c in &probe.interfaces {
            if !c.problems.is_empty() {
                probe.problems.push(format!(
                    "{} does not match schemas/hw1.xml: {}",
                    c.name,
                    c.problems.join("; ")
                ));
            }
        }
        if !probe.interface(iface::PROVIDER1).is_some_and(|c| c.present) {
            probe.problems.push("no Provider1 interface".into());
            return Ok(probe);
        }
        let p: Provider1Proxy<'_> = self.proxy().await?;
        probe.api_version = self.timed("ApiVersion", p.api_version()).await.ok();
        probe.provider_name = self.timed("ProviderName", p.provider_name()).await.ok();
        probe.provider_version = self
            .timed("ProviderVersion", p.provider_version())
            .await
            .ok();
        probe.device_id = self.timed("DeviceId", p.device_id()).await.ok();
        probe.problems.extend(identity_problems(
            probe.api_version,
            probe.provider_name.as_deref(),
            probe.provider_version.as_deref(),
            probe.device_id.as_deref(),
        ));
        probe.knobs = self.timed("Knobs", p.knobs()).await.unwrap_or_default();
        let table = probe.device_id.as_deref().and_then(hw_bounds::by_id);
        for knob in KNOBS {
            let Ok(d) = self
                .timed("Describe", p.describe(knob))
                .await
                .map(|m| description_from(&m))
            else {
                continue;
            };
            if !d.available {
                probe.unavailable.insert(knob.to_string(), d.reason.clone());
            }
            if let (Some(t), Some(lo), Some(hi)) = (table, d.min, d.max) {
                if let Some(w) = t.wider_than_table(knob, lo, hi) {
                    probe.bounds_warnings.push(w);
                }
            }
        }
        for name in [
            "TdpLimit1",
            "GpuPerformanceLevel1",
            "GpuPowerProfile1",
            "BatteryChargeLimit1",
        ] {
            let bus_name = format!("{}.{name}", self.destination);
            let owner = self.owner(&bus_name).await.unwrap_or(None);
            probe.remotes.push(RemoteName {
                interface: name.to_string(),
                owned: owner.is_some(),
                same_owner: owner.as_deref() == Some(unique.as_str()),
                bus_name,
            });
        }
        Ok(probe)
    }

    async fn describe(&self, knob: &str) -> Result<KnobDescription> {
        self.require(iface::PROVIDER1).await?;
        let p: Provider1Proxy<'_> = self.proxy().await?;
        Ok(description_from(
            &self.timed("Describe", p.describe(knob)).await?,
        ))
    }

    async fn release(&self, knobs: &[String]) -> Result<()> {
        self.require(iface::PROVIDER1).await?;
        let p: Provider1Proxy<'_> = self.proxy().await?;
        let k: Vec<&str> = knobs.iter().map(String::as_str).collect();
        self.timed("Release", p.release(&k)).await
    }

    async fn take_control(&self, knobs: &[String]) -> Result<()> {
        if knobs.is_empty() {
            return Err(Error::invalid("TakeControl needs at least one knob"));
        }
        self.require(iface::PROVIDER1).await?;
        let p: Provider1Proxy<'_> = self.proxy().await?;
        let k: Vec<&str> = knobs.iter().map(String::as_str).collect();
        self.timed("TakeControl", p.take_control(&k)).await
    }

    async fn boost(&self) -> Result<BoostState> {
        let r = self.require(iface::POWER_LIMITS1).await?;
        Ok(self.boost_state(r.table).await?.0)
    }

    async fn set_boost(&self, set: &BoostSet) -> Result<u32> {
        let r = self.require(iface::POWER_LIMITS1).await?;
        let (st, p) = self.boost_state(r.table).await?;
        let (mode, limit, offset) = boost_args(set, &st)?;
        self.timed("SetBoost", p.set_boost(&mode, limit, offset))
            .await
    }

    async fn epp(&self) -> Result<EppState> {
        self.require(iface::CPU_ENERGY1).await?;
        Ok(self.epp_state().await?.0)
    }

    async fn set_epp(&self, by_type: &BTreeMap<String, String>) -> Result<()> {
        self.require(iface::CPU_ENERGY1).await?;
        let (st, p) = self.epp_state().await?;
        check_epp(by_type, &st)?;
        let map: HashMap<&str, &str> = by_type
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        self.timed("SetEnergyPreference", p.set_energy_preference(map))
            .await
    }

    async fn cpu_limits(&self) -> Result<CpuLimitsState> {
        let r = self.require(iface::CPU_LIMITS1).await?;
        Ok(self.cpu_limits_state(r.table).await?.0)
    }

    async fn set_cpu_limits(&self, set: &CpuLimitsSet) -> Result<()> {
        let r = self.require(iface::CPU_LIMITS1).await?;
        let (st, p) = self.cpu_limits_state(r.table).await?;
        check_cpu_limits(set, &st, Some(r.table))?;
        let mut map: HashMap<&str, Value<'_>> = HashMap::new();
        if let Some(v) = set.max_perf_pct {
            map.insert("max_perf_pct", Value::U32(v));
        }
        if let Some(v) = set.min_perf_pct {
            map.insert("min_perf_pct", Value::U32(v));
        }
        if let Some(m) = &set.core_type_max_mhz {
            let d: HashMap<String, u32> = m.iter().map(|(k, v)| (k.clone(), *v)).collect();
            map.insert("core_type_max_freq", Value::from(d));
        }
        self.timed("SetCpuLimits", p.set_cpu_limits(map)).await
    }

    async fn soc_balance(&self) -> Result<SocBalanceState> {
        let r = self.require(iface::SOC_BALANCE1).await?;
        Ok(self.soc_state(r.table).await?.0)
    }

    async fn set_soc_balance(&self, balance: u32, offset: u32) -> Result<()> {
        let r = self.require(iface::SOC_BALANCE1).await?;
        let (st, p) = self.soc_state(r.table).await?;
        check_soc(balance, offset, &st)?;
        self.timed("SetSocBalance", p.set_soc_balance(balance, offset))
            .await
    }

    async fn gpu_range(&self) -> Result<GpuRangeState> {
        self.require(iface::GPU_RANGE1).await?;
        Ok(self.gpu_range_state().await?.0)
    }

    async fn set_gpu_range(&self, min_mhz: u32, max_mhz: u32) -> Result<()> {
        self.require(iface::GPU_RANGE1).await?;
        let (st, p) = self.gpu_range_state().await?;
        check_gpu_range(min_mhz, max_mhz, &st)?;
        self.timed("SetAutoRange", p.set_auto_range(min_mhz, max_mhz))
            .await
    }

    async fn fan(&self) -> Result<FanState> {
        let r = self.require(iface::FAN_MODE1).await?;
        Ok(self.fan_state(r.table).await?.0)
    }

    async fn set_fan(&self, mode: &str) -> Result<()> {
        let r = self.require(iface::FAN_MODE1).await?;
        let (st, p) = self.fan_state(r.table).await?;
        if !st.modes.iter().any(|m| m == mode) {
            return Err(Error::invalid(format!(
                "fan mode {mode:?} not in {:?}",
                st.modes
            )));
        }
        self.timed("SetFanMode", p.set_fan_mode(mode)).await
    }

    async fn charge_behaviour(&self) -> Result<ChargeBehaviourState> {
        let r = self.require(iface::BATTERY_CHARGE_BEHAVIOUR1).await?;
        Ok(self.charge_state(r.table).await?.0)
    }

    async fn set_charge_behaviour(&self, value: &str) -> Result<()> {
        let r = self.require(iface::BATTERY_CHARGE_BEHAVIOUR1).await?;
        let (st, p) = self.charge_state(r.table).await?;
        if !st.available.iter().any(|a| a == value) {
            return Err(Error::invalid(format!(
                "charge behaviour {value:?} not in {:?}",
                st.available
            )));
        }
        self.timed("SetChargeBehaviour", p.set_charge_behaviour(value))
            .await
    }

    async fn package_power(&self) -> Result<PackagePower> {
        self.require(iface::PACKAGE_POWER1).await?;
        let p: PackagePower1Proxy<'_> = self.proxy().await?;
        let (milliwatts, window_ms) = self.timed("Sample", p.sample()).await?;
        if window_ms < 1000 || milliwatts % 100 != 0 {
            return Err(Error::DBus(format!(
                "provider sample {milliwatts} mW over {window_ms} ms breaks the Hw1 rules"
            )));
        }
        Ok(PackagePower {
            milliwatts,
            window_ms,
        })
    }
}
