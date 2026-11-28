// SPDX-License-Identifier: GPL-2.0-or-later
//! The real SteamOS Manager client (zbus 5, tokio).

use std::collections::BTreeSet;
use std::future::Future;
use std::time::Duration;

use async_trait::async_trait;
use zbus::names::BusName;
use zbus::proxy::CacheProperties;
use zbus::Connection;

use super::{
    charge_limit_state, check_charge_limit, check_gpu, check_profile, check_tdp, tdp_state,
    Backend, ChargeLimitState, GpuState, HardwareControl, HardwareProbe, HwInterface, ProfileState,
    TdpState, BUS_NAME, MANAGER_PATH, POWERSTATION_BUS_NAME, REMOTE_INTERFACE1,
};
use crate::dbus_util::interfaces_from_introspection;
use crate::error::{Error, Result};

/// Typed proxies for exactly the interfaces this crate may use. Property names and types
/// are copied from `data/interfaces/com.steampowered.SteamOSManager1.xml`.
mod proxies {
    #[zbus::proxy(
        interface = "com.steampowered.SteamOSManager1.TdpLimit1",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait TdpLimit1 {
        #[zbus(property)]
        fn tdp_limit(&self) -> zbus::Result<u32>;
        #[zbus(property)]
        fn set_tdp_limit(&self, value: u32) -> zbus::Result<()>;
        #[zbus(property)]
        fn tdp_limit_min(&self) -> zbus::Result<u32>;
        #[zbus(property)]
        fn tdp_limit_max(&self) -> zbus::Result<u32>;
    }

    #[zbus::proxy(
        interface = "com.steampowered.SteamOSManager1.GpuPerformanceLevel1",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait GpuPerformanceLevel1 {
        #[zbus(property)]
        fn available_gpu_performance_levels(&self) -> zbus::Result<Vec<String>>;
        #[zbus(property)]
        fn gpu_performance_level(&self) -> zbus::Result<String>;
        #[zbus(property)]
        fn set_gpu_performance_level(&self, value: &str) -> zbus::Result<()>;
        #[zbus(property)]
        fn manual_gpu_clock(&self) -> zbus::Result<u32>;
        #[zbus(property)]
        fn set_manual_gpu_clock(&self, value: u32) -> zbus::Result<()>;
        #[zbus(property)]
        fn manual_gpu_clock_min(&self) -> zbus::Result<u32>;
        #[zbus(property)]
        fn manual_gpu_clock_max(&self) -> zbus::Result<u32>;
    }

    #[zbus::proxy(
        interface = "com.steampowered.SteamOSManager1.PerformanceProfile1",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait PerformanceProfile1 {
        #[zbus(property)]
        fn available_performance_profiles(&self) -> zbus::Result<Vec<String>>;
        #[zbus(property)]
        fn performance_profile(&self) -> zbus::Result<String>;
        #[zbus(property)]
        fn set_performance_profile(&self, value: &str) -> zbus::Result<()>;
    }

    #[zbus::proxy(
        interface = "com.steampowered.SteamOSManager1.BatteryChargeLimit1",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait BatteryChargeLimit1 {
        #[zbus(property)]
        fn max_charge_level(&self) -> zbus::Result<i32>;
        #[zbus(property)]
        fn set_max_charge_level(&self, value: i32) -> zbus::Result<()>;
        #[zbus(property)]
        fn suggested_minimum_limit(&self) -> zbus::Result<i32>;
    }

    #[zbus::proxy(
        interface = "com.steampowered.SteamOSManager1.RemoteInterface1",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait RemoteInterface1 {
        #[zbus(property)]
        fn remote_interfaces(&self) -> zbus::Result<Vec<String>>;
    }
}

use proxies::{
    BatteryChargeLimit1Proxy, GpuPerformanceLevel1Proxy, PerformanceProfile1Proxy,
    RemoteInterface1Proxy, TdpLimit1Proxy,
};

/// Default per-call timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// SteamOS Manager client on the session bus.
///
/// Cheap to clone (zbus connections are reference counted). Properties are never cached:
/// each call reads the current values, as bounds and interfaces change at runtime.
///
/// ```no_run
/// # async fn demo() -> bathys_system::Result<()> {
/// use bathys_system::steamos_manager::{HardwareControl, SteamOsManager};
/// let hw = SteamOsManager::connect().await?;
/// if hw.probe().await?.tdp.is_some() {
///     let tdp = hw.tdp().await?;
///     hw.set_tdp(tdp.max).await?;
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct SteamOsManager {
    session: Connection,
    system: Option<Connection>,
    timeout: Duration,
    destination: String,
}

impl SteamOsManager {
    /// Connect to the user's session bus (`DBUS_SESSION_BUS_ADDRESS`), where Steam finds
    /// SteamOS Manager. The system bus is opened lazily, only to check for PowerStation
    /// when [`HardwareControl::probe`] finds relayed interfaces.
    pub async fn connect() -> Result<Self> {
        let session = Connection::session().await?;
        Ok(Self::with_connection(session))
    }

    /// Use an existing connection (tests use a private bus).
    pub fn with_connection(session: Connection) -> Self {
        SteamOsManager {
            session,
            system: None,
            timeout: DEFAULT_TIMEOUT,
            destination: BUS_NAME.to_string(),
        }
    }

    /// Use `system` for the PowerStation check instead of opening the system bus.
    pub fn with_system_connection(mut self, system: Connection) -> Self {
        self.system = Some(system);
        self
    }

    /// Change the per-call timeout (default 5 s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// The session-bus connection in use.
    pub fn connection(&self) -> &Connection {
        &self.session
    }

    async fn timed<T>(&self, what: &str, fut: impl Future<Output = zbus::Result<T>>) -> Result<T> {
        match tokio::time::timeout(self.timeout, fut).await {
            Ok(r) => r.map_err(Error::from),
            Err(_) => Err(Error::Timeout(format!("steamos-manager: {what}"))),
        }
    }

    async fn proxy<'a, P>(&'a self) -> Result<P>
    where
        P: From<zbus::Proxy<'a>> + zbus::proxy::Defaults + 'a,
    {
        let builder = zbus::proxy::Builder::<P>::new(&self.session)
            .destination(self.destination.as_str())?
            .path(MANAGER_PATH)?
            .cache_properties(CacheProperties::No);
        self.timed("proxy", builder.build()).await
    }

    /// Whether the service owns its name or can be bus-activated. Activation is how the
    /// steamos-manager user unit is meant to start (its `.service` file points at systemd).
    async fn service_present(&self) -> Result<bool> {
        let dbus = self
            .timed("bus proxy", zbus::fdo::DBusProxy::new(&self.session))
            .await?;
        let name =
            BusName::try_from(self.destination.as_str()).map_err(|e| Error::DBus(e.to_string()))?;
        if self
            .timed("NameHasOwner", async {
                dbus.name_has_owner(name.clone())
                    .await
                    .map_err(zbus::Error::from)
            })
            .await?
        {
            return Ok(true);
        }
        let activatable = self
            .timed("ListActivatableNames", async {
                dbus.list_activatable_names()
                    .await
                    .map_err(zbus::Error::from)
            })
            .await?;
        Ok(activatable.iter().any(|n| n.as_str() == self.destination))
    }

    /// Interface names registered at `/com/steampowered/SteamOSManager1`.
    async fn interfaces(&self) -> Result<BTreeSet<String>> {
        let introspectable = zbus::fdo::IntrospectableProxy::builder(&self.session)
            .destination(self.destination.as_str())?
            .path(MANAGER_PATH)?
            .cache_properties(CacheProperties::No);
        let introspectable = self.timed("proxy", introspectable.build()).await?;
        let xml = self
            .timed("Introspect", async {
                introspectable.introspect().await.map_err(zbus::Error::from)
            })
            .await?;
        Ok(interfaces_from_introspection(&xml))
    }

    async fn powerstation_present(&self) -> Option<bool> {
        let system = match &self.system {
            Some(c) => c.clone(),
            None => match tokio::time::timeout(self.timeout, Connection::system()).await {
                Ok(Ok(c)) => c,
                _ => return None,
            },
        };
        let dbus = zbus::fdo::DBusProxy::new(&system).await.ok()?;
        let name = BusName::try_from(POWERSTATION_BUS_NAME).ok()?;
        tokio::time::timeout(self.timeout, dbus.name_has_owner(name))
            .await
            .ok()?
            .ok()
    }

    async fn gpu_state(&self, proxy: &GpuPerformanceLevel1Proxy<'_>) -> Result<GpuState> {
        let levels = self
            .timed(
                "AvailableGpuPerformanceLevels",
                proxy.available_gpu_performance_levels(),
            )
            .await?;
        let level = self
            .timed("GpuPerformanceLevel", proxy.gpu_performance_level())
            .await?;
        // The clock properties fail on devices without a manual-clock driver; they are optional.
        let clock_mhz = self
            .timed("ManualGpuClock", proxy.manual_gpu_clock())
            .await
            .ok();
        let min = self
            .timed("ManualGpuClockMin", proxy.manual_gpu_clock_min())
            .await
            .ok();
        let max = self
            .timed("ManualGpuClockMax", proxy.manual_gpu_clock_max())
            .await
            .ok();
        let (min, max) = match (min, max) {
            (Some(lo), Some(hi)) if hi > 0 && lo <= hi => (Some(lo), Some(hi)),
            _ => (None, None),
        };
        Ok(GpuState {
            level,
            levels,
            clock_mhz,
            min,
            max,
        })
    }

    async fn tdp_state(&self, proxy: &TdpLimit1Proxy<'_>) -> Result<TdpState> {
        let min = self.timed("TdpLimitMin", proxy.tdp_limit_min()).await?;
        let max = self.timed("TdpLimitMax", proxy.tdp_limit_max()).await?;
        let watts = self.timed("TdpLimit", proxy.tdp_limit()).await?;
        tdp_state(watts, min, max)
    }

    async fn profile_state(&self, proxy: &PerformanceProfile1Proxy<'_>) -> Result<ProfileState> {
        let available = self
            .timed(
                "AvailablePerformanceProfiles",
                proxy.available_performance_profiles(),
            )
            .await?;
        let profile = self
            .timed("PerformanceProfile", proxy.performance_profile())
            .await?;
        Ok(ProfileState { profile, available })
    }

    async fn charge_state(&self, proxy: &BatteryChargeLimit1Proxy<'_>) -> Result<ChargeLimitState> {
        let level = self
            .timed("MaxChargeLevel", proxy.max_charge_level())
            .await?;
        let min = self
            .timed("SuggestedMinimumLimit", proxy.suggested_minimum_limit())
            .await?;
        Ok(charge_limit_state(level, min))
    }
}

#[async_trait]
impl HardwareControl for SteamOsManager {
    async fn probe(&self) -> Result<HardwareProbe> {
        let mut probe = HardwareProbe {
            service_present: self.service_present().await?,
            ..Default::default()
        };
        if !probe.service_present {
            return Ok(probe);
        }
        let ifaces = match self.interfaces().await {
            Ok(i) => i,
            // Activation failed, or nothing registered at the path (yet): nothing supported.
            Err(Error::Unsupported(msg)) => {
                if msg.contains(".Spawn.") || msg.contains("ServiceUnknown") {
                    probe.service_present = false;
                }
                return Ok(probe);
            }
            Err(e) => return Err(e),
        };
        if ifaces.contains(REMOTE_INTERFACE1) {
            let remote: RemoteInterface1Proxy<'_> = self.proxy().await?;
            probe.relayed_interfaces = self
                .timed("RemoteInterfaces", remote.remote_interfaces())
                .await
                .unwrap_or_default();
        }
        for iface in HwInterface::ALL {
            let backend = ifaces.contains(iface.dbus_name()).then(|| {
                if probe
                    .relayed_interfaces
                    .iter()
                    .any(|r| r == iface.dbus_name())
                {
                    Backend::SteamOsManagerRemote
                } else {
                    Backend::SteamOsManager
                }
            });
            probe.set(iface, backend);
        }
        if !probe.relayed_interfaces.is_empty() {
            probe.powerstation_on_system_bus = self.powerstation_present().await;
        }
        Ok(probe)
    }

    async fn tdp(&self) -> Result<TdpState> {
        let p: TdpLimit1Proxy<'_> = self.proxy().await?;
        self.tdp_state(&p).await
    }

    async fn set_tdp(&self, watts: u32) -> Result<()> {
        let p: TdpLimit1Proxy<'_> = self.proxy().await?;
        let state = self.tdp_state(&p).await?;
        check_tdp(watts, &state)?;
        self.timed("set TdpLimit", p.set_tdp_limit(watts)).await
    }

    async fn gpu(&self) -> Result<GpuState> {
        let p: GpuPerformanceLevel1Proxy<'_> = self.proxy().await?;
        self.gpu_state(&p).await
    }

    async fn set_gpu(&self, level: &str, clock_mhz: Option<u32>) -> Result<()> {
        let p: GpuPerformanceLevel1Proxy<'_> = self.proxy().await?;
        let state = self.gpu_state(&p).await?;
        check_gpu(level, clock_mhz, &state)?;
        if state.level != level {
            self.timed(
                "set GpuPerformanceLevel",
                p.set_gpu_performance_level(level),
            )
            .await?;
        }
        if let Some(clock) = clock_mhz {
            self.timed("set ManualGpuClock", p.set_manual_gpu_clock(clock))
                .await?;
        }
        Ok(())
    }

    async fn profile(&self) -> Result<ProfileState> {
        let p: PerformanceProfile1Proxy<'_> = self.proxy().await?;
        self.profile_state(&p).await
    }

    async fn set_profile(&self, profile: &str) -> Result<()> {
        let p: PerformanceProfile1Proxy<'_> = self.proxy().await?;
        let state = self.profile_state(&p).await?;
        check_profile(profile, &state)?;
        self.timed("set PerformanceProfile", p.set_performance_profile(profile))
            .await
    }

    async fn charge_limit(&self) -> Result<ChargeLimitState> {
        let p: BatteryChargeLimit1Proxy<'_> = self.proxy().await?;
        self.charge_state(&p).await
    }

    async fn set_charge_limit(&self, percent: u8) -> Result<()> {
        let p: BatteryChargeLimit1Proxy<'_> = self.proxy().await?;
        let state = self.charge_state(&p).await?;
        check_charge_limit(percent, &state)?;
        self.timed(
            "set MaxChargeLevel",
            p.set_max_charge_level(i32::from(percent)),
        )
        .await
    }

    async fn reset_charge_limit(&self) -> Result<()> {
        let p: BatteryChargeLimit1Proxy<'_> = self.proxy().await?;
        // Read first so a missing interface is reported as unsupported, not as a set failure.
        self.charge_state(&p).await?;
        self.timed("reset MaxChargeLevel", p.set_max_charge_level(-1))
            .await
    }
}
