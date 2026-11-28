// SPDX-License-Identifier: GPL-2.0-or-later
//! The real SteamOS Manager client (zbus 5, tokio).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use zbus::names::BusName;
use zbus::proxy::CacheProperties;
use zbus::Connection;

use super::{
    charge_level_to_send, charge_limit_state, check_charge_limit, check_choice, check_gpu,
    check_profile, check_tdp, fan_control_value, fan_state, tdp_state, Backend, ChargeLimitState,
    CpuBoostState, DeviceModel, FanState, GovernorState, GpuState, HardwareControl, HardwareProbe,
    HwInterface, ProfileState, RemoteInfo, TdpState, BUS_NAME, HW1_REMOTE_PREFIX, MANAGER2,
    MANAGER_PATH, POWERSTATION_BUS_NAME, REMOTE_INTERFACE1,
};
use crate::dbus_util::interfaces_from_introspection;
use crate::error::{Error, Result};
use crate::fs_util::{read_text, SMALL_FILE_LIMIT};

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
        interface = "com.steampowered.SteamOSManager1.GpuPowerProfile1",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait GpuPowerProfile1 {
        #[zbus(property)]
        fn available_gpu_power_profiles(&self) -> zbus::Result<Vec<String>>;
        #[zbus(property)]
        fn gpu_power_profile(&self) -> zbus::Result<String>;
        #[zbus(property)]
        fn set_gpu_power_profile(&self, value: &str) -> zbus::Result<()>;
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
        interface = "com.steampowered.SteamOSManager1.CpuBoost1",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait CpuBoost1 {
        #[zbus(property)]
        fn cpu_boost_state(&self) -> zbus::Result<u32>;
        #[zbus(property)]
        fn set_cpu_boost_state(&self, value: u32) -> zbus::Result<()>;
    }

    #[zbus::proxy(
        interface = "com.steampowered.SteamOSManager1.CpuScaling1",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait CpuScaling1 {
        #[zbus(property)]
        fn available_cpu_scaling_governors(&self) -> zbus::Result<Vec<String>>;
        #[zbus(property)]
        fn cpu_scaling_governor(&self) -> zbus::Result<String>;
        #[zbus(property)]
        fn set_cpu_scaling_governor(&self, value: &str) -> zbus::Result<()>;
    }

    #[zbus::proxy(
        interface = "com.steampowered.SteamOSManager1.FanControl1",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait FanControl1 {
        #[zbus(property)]
        fn fan_control_state(&self) -> zbus::Result<u32>;
        #[zbus(property)]
        fn set_fan_control_state(&self, value: u32) -> zbus::Result<()>;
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

    #[zbus::proxy(
        interface = "com.steampowered.SteamOSManager1.Manager2",
        default_service = "com.steampowered.SteamOSManager1",
        default_path = "/com/steampowered/SteamOSManager1"
    )]
    pub(super) trait Manager2 {
        #[zbus(property)]
        fn device_model(&self) -> zbus::Result<(String, String)>;
    }
}

use proxies::{
    BatteryChargeLimit1Proxy, CpuBoost1Proxy, CpuScaling1Proxy, FanControl1Proxy,
    GpuPerformanceLevel1Proxy, GpuPowerProfile1Proxy, Manager2Proxy, PerformanceProfile1Proxy,
    RemoteInterface1Proxy, TdpLimit1Proxy,
};

/// Default per-call timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a setter polls for its value to read back (SPEC §11.2: up to 1 s).
pub const DEFAULT_READ_BACK: Duration = Duration::from_secs(1);
/// Interval between read-back polls.
const READ_BACK_POLL: Duration = Duration::from_millis(50);
/// Where steamos-manager reads remote registrations, in its order (`/etc` wins).
pub const DEFAULT_REMOTE_CONFIG_DIRS: [&str; 2] = [
    "/usr/share/steamos-manager/remotes.d",
    "/etc/steamos-manager/remotes.d",
];

/// SteamOS Manager client on the session bus.
///
/// Cheap to clone (zbus connections are reference counted). Nothing is cached: each call
/// introspects the manager object and reads the current values, as interfaces and bounds
/// change at runtime.
///
/// ```no_run
/// # async fn demo() -> bathys_system::Result<()> {
/// use bathys_system::steamos_manager::{HardwareControl, SteamOsManager};
/// let hw = SteamOsManager::connect().await?;
/// if hw.probe().await?.tdp.is_some() {
///     let tdp = hw.tdp().await?;
///     hw.set_tdp(tdp.max).await?; // EBUSY if it does not read back within 1 s
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone)]
pub struct SteamOsManager {
    session: Connection,
    system: Option<Connection>,
    timeout: Duration,
    read_back: Duration,
    destination: String,
    remote_config_dirs: Vec<PathBuf>,
}

impl SteamOsManager {
    /// Connect to the user's session bus (`DBUS_SESSION_BUS_ADDRESS`), where Steam finds
    /// SteamOS Manager. The system bus is opened lazily, only to look up who serves
    /// relayed interfaces when [`HardwareControl::probe`] finds some.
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
            read_back: DEFAULT_READ_BACK,
            destination: BUS_NAME.to_string(),
            remote_config_dirs: DEFAULT_REMOTE_CONFIG_DIRS
                .iter()
                .map(PathBuf::from)
                .collect(),
        }
    }

    /// Use `system` for remote lookups (`NameHasOwner`) instead of opening the system bus.
    pub fn with_system_connection(mut self, system: Connection) -> Self {
        self.system = Some(system);
        self
    }

    /// Change the per-call timeout (default 5 s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Change the read-back window (default [`DEFAULT_READ_BACK`]).
    pub fn with_read_back(mut self, window: Duration) -> Self {
        self.read_back = window;
        self
    }

    /// Read `remotes.d` registrations from these directories, in order (later files win),
    /// instead of [`DEFAULT_REMOTE_CONFIG_DIRS`].
    pub fn with_remote_config_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.remote_config_dirs = dirs;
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

    /// Introspect and require `iface` (every call does this: nothing is cached).
    async fn require(&self, iface: HwInterface) -> Result<BTreeSet<String>> {
        let ifaces = self.interfaces().await?;
        if !ifaces.contains(iface.dbus_name()) {
            return Err(Error::unsupported(format!("{iface} not present")));
        }
        Ok(ifaces)
    }

    async fn system_bus(&self) -> Option<Connection> {
        match &self.system {
            Some(c) => Some(c.clone()),
            None => match tokio::time::timeout(self.timeout, Connection::system()).await {
                Ok(Ok(c)) => Some(c),
                _ => None,
            },
        }
    }

    async fn name_has_owner(system: &Connection, name: &str, timeout: Duration) -> Option<bool> {
        let dbus = zbus::fdo::DBusProxy::new(system).await.ok()?;
        let name = BusName::try_from(name).ok()?;
        tokio::time::timeout(timeout, dbus.name_has_owner(name))
            .await
            .ok()?
            .ok()
    }

    /// `RemoteInterfaces`, or empty when `RemoteInterface1` is absent.
    async fn relayed(&self, ifaces: &BTreeSet<String>) -> Result<Vec<String>> {
        if !ifaces.contains(REMOTE_INTERFACE1) {
            return Ok(Vec::new());
        }
        let remote: RemoteInterface1Proxy<'_> = self.proxy().await?;
        Ok(self
            .timed("RemoteInterfaces", remote.remote_interfaces())
            .await
            .unwrap_or_default())
    }

    /// Who serves each relayed interface (module docs).
    async fn remote_infos(&self, relayed: &[String]) -> Vec<RemoteInfo> {
        if relayed.is_empty() {
            return Vec::new();
        }
        let configured = remote_bus_names(&self.remote_config_dirs);
        let system = self.system_bus().await;
        let mut out = Vec::new();
        for interface in relayed {
            let short = interface
                .strip_prefix("com.steampowered.SteamOSManager1.")
                .unwrap_or(interface);
            let mut bus_name = configured.get(short).cloned();
            let mut has_owner = None;
            if let (Some(b), Some(sys)) = (&bus_name, &system) {
                has_owner = Self::name_has_owner(sys, b, self.timeout).await;
            }
            if bus_name.is_none() {
                if let (Some(hw1), Some(sys)) = (
                    HwInterface::from_dbus_name(interface)
                        .and_then(HwInterface::hw1_remote_bus_name),
                    &system,
                ) {
                    if Self::name_has_owner(sys, hw1, self.timeout).await == Some(true) {
                        bus_name = Some(hw1.to_string());
                        has_owner = Some(true);
                    }
                }
            }
            let cooperative = bus_name
                .as_deref()
                .is_some_and(|b| b.starts_with(HW1_REMOTE_PREFIX));
            out.push(RemoteInfo {
                interface: interface.clone(),
                bus_name,
                has_owner,
                cooperative,
            });
        }
        out
    }

    /// The backend id that answers `iface` now, for "not applied" messages.
    async fn owner_label(&self, iface: HwInterface) -> String {
        let Ok(ifaces) = self.interfaces().await else {
            return "steamos-manager".to_string();
        };
        let relayed = self.relayed(&ifaces).await.unwrap_or_default();
        if relayed.iter().any(|r| r == iface.dbus_name()) {
            let infos = self
                .remote_infos(std::slice::from_ref(&iface.dbus_name().to_string()))
                .await;
            infos
                .first()
                .map(RemoteInfo::backend_id)
                .unwrap_or_else(|| "steamos-manager-remote".to_string())
        } else {
            "steamos-manager".to_string()
        }
    }

    /// Poll `read` until it returns `want` or the read-back window ends (SPEC §11.2).
    async fn read_back<T, F, Fut>(
        &self,
        iface: HwInterface,
        what: &str,
        want: T,
        read: F,
    ) -> Result<()>
    where
        T: PartialEq + Debug,
        F: Fn() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let deadline = Instant::now() + self.read_back;
        loop {
            let got = read().await?;
            if got == want {
                return Ok(());
            }
            if Instant::now() >= deadline {
                let owner = self.owner_label(iface).await;
                return Err(Error::busy(format!(
                    "not applied: {what} reads {got:?}, set {want:?} (owner: {owner})"
                )));
            }
            tokio::time::sleep(READ_BACK_POLL).await;
        }
    }

    async fn device_model_with(&self, ifaces: &BTreeSet<String>) -> Result<Option<DeviceModel>> {
        if !ifaces.contains(MANAGER2) {
            return Ok(None);
        }
        let p: Manager2Proxy<'_> = self.proxy().await?;
        let (device, variant) = self.timed("DeviceModel", p.device_model()).await?;
        Ok(Some(DeviceModel { device, variant }))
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

    async fn gpu_power_profile_state(
        &self,
        proxy: &GpuPowerProfile1Proxy<'_>,
    ) -> Result<ProfileState> {
        let available = self
            .timed(
                "AvailableGpuPowerProfiles",
                proxy.available_gpu_power_profiles(),
            )
            .await?;
        let profile = self
            .timed("GpuPowerProfile", proxy.gpu_power_profile())
            .await?;
        Ok(ProfileState { profile, available })
    }

    async fn governor_state(&self, proxy: &CpuScaling1Proxy<'_>) -> Result<GovernorState> {
        let available = self
            .timed(
                "AvailableCpuScalingGovernors",
                proxy.available_cpu_scaling_governors(),
            )
            .await?;
        let governor = self
            .timed("CpuScalingGovernor", proxy.cpu_scaling_governor())
            .await?;
        Ok(GovernorState {
            governor,
            available,
        })
    }

    async fn boost_state(&self, proxy: &CpuBoost1Proxy<'_>) -> Result<CpuBoostState> {
        match self.timed("CpuBoostState", proxy.cpu_boost_state()).await? {
            0 => Ok(CpuBoostState { enabled: false }),
            1 => Ok(CpuBoostState { enabled: true }),
            v => Err(Error::unsupported(format!("unknown CpuBoostState {v}"))),
        }
    }

    async fn fan_state(&self, proxy: &FanControl1Proxy<'_>) -> Result<FanState> {
        fan_state(
            self.timed("FanControlState", proxy.fan_control_state())
                .await?,
        )
    }

    async fn charge_state(
        &self,
        proxy: &BatteryChargeLimit1Proxy<'_>,
        steam_deck: bool,
    ) -> Result<ChargeLimitState> {
        let level = self
            .timed("MaxChargeLevel", proxy.max_charge_level())
            .await?;
        let min = self
            .timed("SuggestedMinimumLimit", proxy.suggested_minimum_limit())
            .await?;
        charge_limit_state(level, min, steam_deck)
    }

    async fn is_steam_deck(&self, ifaces: &BTreeSet<String>) -> Result<bool> {
        Ok(self
            .device_model_with(ifaces)
            .await?
            .is_some_and(|m| m.is_steam_deck()))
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
        probe.relayed_interfaces = self.relayed(&ifaces).await?;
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
        probe.device_model = self.device_model_with(&ifaces).await.ok().flatten();
        if !probe.relayed_interfaces.is_empty() {
            probe.remotes = self.remote_infos(&probe.relayed_interfaces).await;
            if let Some(sys) = self.system_bus().await {
                probe.powerstation_on_system_bus =
                    Self::name_has_owner(&sys, POWERSTATION_BUS_NAME, self.timeout).await;
            }
        }
        Ok(probe)
    }

    async fn tdp(&self) -> Result<TdpState> {
        self.require(HwInterface::TdpLimit1).await?;
        let p: TdpLimit1Proxy<'_> = self.proxy().await?;
        self.tdp_state(&p).await
    }

    async fn set_tdp(&self, watts: u32) -> Result<()> {
        self.require(HwInterface::TdpLimit1).await?;
        let p: TdpLimit1Proxy<'_> = self.proxy().await?;
        let state = self.tdp_state(&p).await?;
        check_tdp(watts, &state)?;
        self.timed("set TdpLimit", p.set_tdp_limit(watts)).await?;
        self.read_back(HwInterface::TdpLimit1, "TdpLimit", watts, || async {
            self.timed("TdpLimit", p.tdp_limit()).await
        })
        .await
    }

    async fn gpu(&self) -> Result<GpuState> {
        self.require(HwInterface::GpuPerformanceLevel1).await?;
        let p: GpuPerformanceLevel1Proxy<'_> = self.proxy().await?;
        self.gpu_state(&p).await
    }

    async fn set_gpu(&self, level: &str, clock_mhz: Option<u32>) -> Result<()> {
        self.require(HwInterface::GpuPerformanceLevel1).await?;
        let p: GpuPerformanceLevel1Proxy<'_> = self.proxy().await?;
        let state = self.gpu_state(&p).await?;
        check_gpu(level, clock_mhz, &state)?;
        if state.level != level {
            self.timed(
                "set GpuPerformanceLevel",
                p.set_gpu_performance_level(level),
            )
            .await?;
            self.read_back(
                HwInterface::GpuPerformanceLevel1,
                "GpuPerformanceLevel",
                level.to_string(),
                || async {
                    self.timed("GpuPerformanceLevel", p.gpu_performance_level())
                        .await
                },
            )
            .await?;
        }
        if let Some(clock) = clock_mhz {
            self.timed("set ManualGpuClock", p.set_manual_gpu_clock(clock))
                .await?;
            self.read_back(
                HwInterface::GpuPerformanceLevel1,
                "ManualGpuClock",
                clock,
                || async { self.timed("ManualGpuClock", p.manual_gpu_clock()).await },
            )
            .await?;
        }
        Ok(())
    }

    async fn gpu_power_profile(&self) -> Result<ProfileState> {
        self.require(HwInterface::GpuPowerProfile1).await?;
        let p: GpuPowerProfile1Proxy<'_> = self.proxy().await?;
        self.gpu_power_profile_state(&p).await
    }

    async fn set_gpu_power_profile(&self, profile: &str) -> Result<()> {
        self.require(HwInterface::GpuPowerProfile1).await?;
        let p: GpuPowerProfile1Proxy<'_> = self.proxy().await?;
        let state = self.gpu_power_profile_state(&p).await?;
        check_choice("GPU power profile", profile, &state.available)?;
        self.timed("set GpuPowerProfile", p.set_gpu_power_profile(profile))
            .await?;
        self.read_back(
            HwInterface::GpuPowerProfile1,
            "GpuPowerProfile",
            profile.to_string(),
            || async { self.timed("GpuPowerProfile", p.gpu_power_profile()).await },
        )
        .await
    }

    async fn profile(&self) -> Result<ProfileState> {
        self.require(HwInterface::PerformanceProfile1).await?;
        let p: PerformanceProfile1Proxy<'_> = self.proxy().await?;
        self.profile_state(&p).await
    }

    async fn set_profile(&self, profile: &str) -> Result<()> {
        self.require(HwInterface::PerformanceProfile1).await?;
        let p: PerformanceProfile1Proxy<'_> = self.proxy().await?;
        let state = self.profile_state(&p).await?;
        check_profile(profile, &state)?;
        self.timed("set PerformanceProfile", p.set_performance_profile(profile))
            .await?;
        self.read_back(
            HwInterface::PerformanceProfile1,
            "PerformanceProfile",
            profile.to_string(),
            || async {
                self.timed("PerformanceProfile", p.performance_profile())
                    .await
            },
        )
        .await
    }

    async fn cpu_boost(&self) -> Result<CpuBoostState> {
        self.require(HwInterface::CpuBoost1).await?;
        let p: CpuBoost1Proxy<'_> = self.proxy().await?;
        self.boost_state(&p).await
    }

    async fn set_cpu_boost(&self, enabled: bool) -> Result<()> {
        self.require(HwInterface::CpuBoost1).await?;
        let p: CpuBoost1Proxy<'_> = self.proxy().await?;
        self.boost_state(&p).await?;
        self.timed(
            "set CpuBoostState",
            p.set_cpu_boost_state(u32::from(enabled)),
        )
        .await?;
        self.read_back(
            HwInterface::CpuBoost1,
            "CpuBoostState",
            CpuBoostState { enabled },
            || self.boost_state(&p),
        )
        .await
    }

    async fn governor(&self) -> Result<GovernorState> {
        self.require(HwInterface::CpuScaling1).await?;
        let p: CpuScaling1Proxy<'_> = self.proxy().await?;
        self.governor_state(&p).await
    }

    async fn set_governor(&self, governor: &str) -> Result<()> {
        self.require(HwInterface::CpuScaling1).await?;
        let p: CpuScaling1Proxy<'_> = self.proxy().await?;
        let state = self.governor_state(&p).await?;
        check_choice("CPU governor", governor, &state.available)?;
        self.timed(
            "set CpuScalingGovernor",
            p.set_cpu_scaling_governor(governor),
        )
        .await?;
        self.read_back(
            HwInterface::CpuScaling1,
            "CpuScalingGovernor",
            governor.to_string(),
            || async {
                self.timed("CpuScalingGovernor", p.cpu_scaling_governor())
                    .await
            },
        )
        .await
    }

    async fn fan(&self) -> Result<FanState> {
        self.require(HwInterface::FanControl1).await?;
        let p: FanControl1Proxy<'_> = self.proxy().await?;
        self.fan_state(&p).await
    }

    async fn set_fan(&self, mode: &str) -> Result<()> {
        self.require(HwInterface::FanControl1).await?;
        let value = fan_control_value(mode)?;
        let p: FanControl1Proxy<'_> = self.proxy().await?;
        self.fan_state(&p).await?;
        self.timed("set FanControlState", p.set_fan_control_state(value))
            .await?;
        self.read_back(
            HwInterface::FanControl1,
            "FanControlState",
            value,
            || async { self.timed("FanControlState", p.fan_control_state()).await },
        )
        .await
    }

    async fn charge_limit(&self) -> Result<ChargeLimitState> {
        let ifaces = self.require(HwInterface::BatteryChargeLimit1).await?;
        let deck = self.is_steam_deck(&ifaces).await?;
        let p: BatteryChargeLimit1Proxy<'_> = self.proxy().await?;
        self.charge_state(&p, deck).await
    }

    async fn set_charge_limit(&self, percent: u8) -> Result<()> {
        let ifaces = self.require(HwInterface::BatteryChargeLimit1).await?;
        let deck = self.is_steam_deck(&ifaces).await?;
        let p: BatteryChargeLimit1Proxy<'_> = self.proxy().await?;
        // A level reported as unknown (-1 off the Deck) must not block setting one.
        let min = self
            .timed("SuggestedMinimumLimit", p.suggested_minimum_limit())
            .await?;
        let bounds = charge_limit_state(100, min, deck)?;
        check_charge_limit(percent, &bounds)?;
        self.timed(
            "set MaxChargeLevel",
            p.set_max_charge_level(charge_level_to_send(percent, deck)),
        )
        .await?;
        self.read_back(
            HwInterface::BatteryChargeLimit1,
            "MaxChargeLevel",
            Some(percent),
            || async { Ok(self.charge_state(&p, deck).await.ok().map(|s| s.percent)) },
        )
        .await
    }

    async fn device_model(&self) -> Result<Option<DeviceModel>> {
        let ifaces = self.interfaces().await?;
        self.device_model_with(&ifaces).await
    }
}

/// `remotes.d` registrations: interface short name (section) → `bus_name`, reading the
/// `*.toml` files of each directory in name order, later ones overriding earlier ones (the
/// `config` crate's merge order in steamos-manager). Unreadable files are skipped: this is
/// only used to name who serves an interface in health and error messages.
pub(crate) fn remote_bus_names(dirs: &[PathBuf]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "toml"))
            .collect();
        files.sort();
        for f in files {
            if let Ok(text) = read_text(Path::new(&f), SMALL_FILE_LIMIT) {
                out.extend(parse_remotes_toml(&text));
            }
        }
    }
    out
}

/// The `[Section]` / `bus_name = "..."` pairs of one `remotes.d` file. Only this subset of
/// TOML is read: section headers and basic or literal string values of `bus_name`.
pub(crate) fn parse_remotes_toml(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut section: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            section = rest
                .split_once(']')
                .map(|(name, _)| name.trim().trim_matches('"').to_string())
                .filter(|n| !n.is_empty() && !n.starts_with('['));
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        if key.trim() != "bus_name" {
            continue;
        }
        let value = value.trim();
        let quote = match value.chars().next() {
            Some(q @ ('"' | '\'')) => q,
            _ => continue,
        };
        let Some(end) = value[1..].find(quote) else {
            continue;
        };
        if let Some(s) = &section {
            out.push((s.clone(), value[1..1 + end].to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_toml_subset() {
        let text = r#"
# oxp3-hw
[TdpLimit1]
bus_name = "io.github.featherwolf.Bathysphere.Hw1.TdpLimit1"
object_path = "/io/github/featherwolf/Bathysphere/Hw1/SteamOSManager"

[ GpuPerformanceLevel1 ]
bus_name='io.github.featherwolf.Bathysphere.Hw1.GpuPerformanceLevel1' # comment
[[array]]
bus_name = "ignored"
[Broken
bus_name = "ignored too"
[NoName]
bus_name = unquoted
"#;
        assert_eq!(
            parse_remotes_toml(text),
            vec![
                (
                    "TdpLimit1".to_string(),
                    "io.github.featherwolf.Bathysphere.Hw1.TdpLimit1".to_string()
                ),
                (
                    "GpuPerformanceLevel1".to_string(),
                    "io.github.featherwolf.Bathysphere.Hw1.GpuPerformanceLevel1".to_string()
                ),
            ]
        );
    }

    #[test]
    fn remotes_dirs_merge_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let usr = dir.path().join("usr");
        let etc = dir.path().join("etc");
        std::fs::create_dir_all(&usr).unwrap();
        std::fs::create_dir_all(&etc).unwrap();
        std::fs::write(
            usr.join("50-a.toml"),
            "[TdpLimit1]\nbus_name = \"a.Tdp\"\n[FanControl1]\nbus_name = \"a.Fan\"\n",
        )
        .unwrap();
        std::fs::write(usr.join("60-b.toml"), "[TdpLimit1]\nbus_name = \"b.Tdp\"\n").unwrap();
        std::fs::write(usr.join("70-c.conf"), "[TdpLimit1]\nbus_name = \"c.Tdp\"\n").unwrap();
        std::fs::write(
            etc.join("10-z.toml"),
            "[FanControl1]\nbus_name = \"z.Fan\"\n",
        )
        .unwrap();
        let m = remote_bus_names(&[usr, etc, dir.path().join("missing")]);
        assert_eq!(m.get("TdpLimit1").map(String::as_str), Some("b.Tdp"));
        assert_eq!(m.get("FanControl1").map(String::as_str), Some("z.Fan"));
        assert_eq!(m.len(), 2);
    }
}
