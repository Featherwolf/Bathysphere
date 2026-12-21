// SPDX-License-Identifier: GPL-2.0-or-later
//! The connected hardware backends ([`Backends`]) for each [`super::HardwareBackends`] choice,
//! the "absent" stand-ins for a backend that is not there, the provider revocation predicate and
//! the fake sleep source.
//!
//! Connecting never fails hostd's start: a bus that cannot be reached leaves its backends absent
//! (every knob they serve is `ENOTSUP`, health says absent). Nothing here caches a value; the
//! bathys-system clients introspect on every call.

use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use tokio::sync::broadcast;

use bathys_system::bluez::{AbsentBluetooth, BluetoothControl, Bluez};
use bathys_system::error::{Error, Result};
use bathys_system::hw1::{
    BoostSet, BoostState, ChargeBehaviourState, CpuLimitsSet, CpuLimitsState, EppState, FakeHw1, GpuRangeState,
    Hw1Client, Hw1Control, Hw1Probe, KnobDescription, PackagePower, RevocationCheck, SocBalanceState,
};
use bathys_system::logind::{Logind, SleepEvent};
use bathys_system::power_profiles::{EnergyControl, EnergyProbe, EnergyState, PowerProfiles, ProfileHold};
use bathys_system::steamos_manager::{
    ChargeLimitState, CpuBoostState, DeviceModel, FanState, GovernorState, GpuState, HardwareControl, HardwareProbe,
    ProfileState, SteamOsManager, TdpState, DEFAULT_REMOTE_CONFIG_DIRS,
};
use zbus::Connection;

use super::looks::{LookBackend, SessionPaths};
use super::{HardwareBackends, HardwareConfig};

/// logind's `PrepareForSleep` for the in-memory backends: the test sends events.
#[derive(Debug, Clone)]
pub struct FakeSleep {
    tx: broadcast::Sender<SleepEvent>,
}

impl Default for FakeSleep {
    fn default() -> Self {
        FakeSleep::new()
    }
}

impl FakeSleep {
    /// A source with no listener yet.
    pub fn new() -> FakeSleep {
        FakeSleep { tx: broadcast::channel(16).0 }
    }

    /// Send `PrepareForSleep(true)` ([`SleepEvent::Suspending`]) or `(false)`.
    pub fn send(&self, e: SleepEvent) {
        let _ = self.tx.send(e);
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<SleepEvent> {
        self.tx.subscribe()
    }
}

/// steamos-manager that is not there.
#[derive(Debug, Clone, Copy, Default)]
pub struct AbsentSom;

fn som_absent<T>() -> Result<T> {
    Err(Error::Unsupported("steamos-manager is not running".into()))
}

#[async_trait]
impl HardwareControl for AbsentSom {
    async fn probe(&self) -> Result<HardwareProbe> {
        Ok(HardwareProbe::default())
    }
    async fn tdp(&self) -> Result<TdpState> {
        som_absent()
    }
    async fn set_tdp(&self, _: u32) -> Result<()> {
        som_absent()
    }
    async fn gpu(&self) -> Result<GpuState> {
        som_absent()
    }
    async fn set_gpu(&self, _: &str, _: Option<u32>) -> Result<()> {
        som_absent()
    }
    async fn gpu_power_profile(&self) -> Result<ProfileState> {
        som_absent()
    }
    async fn set_gpu_power_profile(&self, _: &str) -> Result<()> {
        som_absent()
    }
    async fn profile(&self) -> Result<ProfileState> {
        som_absent()
    }
    async fn set_profile(&self, _: &str) -> Result<()> {
        som_absent()
    }
    async fn cpu_boost(&self) -> Result<CpuBoostState> {
        som_absent()
    }
    async fn set_cpu_boost(&self, _: bool) -> Result<()> {
        som_absent()
    }
    async fn governor(&self) -> Result<GovernorState> {
        som_absent()
    }
    async fn set_governor(&self, _: &str) -> Result<()> {
        som_absent()
    }
    async fn fan(&self) -> Result<FanState> {
        som_absent()
    }
    async fn set_fan(&self, _: &str) -> Result<()> {
        som_absent()
    }
    async fn charge_limit(&self) -> Result<ChargeLimitState> {
        som_absent()
    }
    async fn set_charge_limit(&self, _: u8) -> Result<()> {
        som_absent()
    }
    async fn device_model(&self) -> Result<Option<DeviceModel>> {
        Ok(None)
    }
}

/// No power-profiles-daemon.
#[derive(Debug, Clone, Copy, Default)]
pub struct AbsentEnergy;

fn ppd_absent<T>() -> Result<T> {
    Err(Error::Unsupported("power-profiles-daemon is not running".into()))
}

#[async_trait]
impl EnergyControl for AbsentEnergy {
    async fn probe(&self) -> Result<EnergyProbe> {
        Ok(EnergyProbe::default())
    }
    async fn energy(&self, _: &str) -> Result<EnergyState> {
        ppd_absent()
    }
    async fn set_energy(&self, _: &str, _: &str, _: &str) -> Result<()> {
        ppd_absent()
    }
    async fn release(&self, _: &str) -> Result<()> {
        Ok(())
    }
    async fn release_all(&self) -> Result<()> {
        Ok(())
    }
    async fn holds(&self) -> Result<Vec<ProfileHold>> {
        Ok(Vec::new())
    }
}

/// No Hw1 provider installed.
#[derive(Debug, Clone, Copy, Default)]
pub struct AbsentHw1;

fn hw1_absent<T>() -> Result<T> {
    Err(Error::Unsupported("provider not installed".into()))
}

#[async_trait]
impl Hw1Control for AbsentHw1 {
    async fn probe(&self) -> Result<Hw1Probe> {
        Ok(Hw1Probe::default())
    }
    async fn describe(&self, _: &str) -> Result<KnobDescription> {
        hw1_absent()
    }
    async fn release(&self, _: &[String]) -> Result<()> {
        Ok(())
    }
    async fn take_control(&self, _: &[String]) -> Result<()> {
        hw1_absent()
    }
    async fn boost(&self) -> Result<BoostState> {
        hw1_absent()
    }
    async fn set_boost(&self, _: &BoostSet) -> Result<u32> {
        hw1_absent()
    }
    async fn epp(&self) -> Result<EppState> {
        hw1_absent()
    }
    async fn set_epp(&self, _: &std::collections::BTreeMap<String, String>) -> Result<()> {
        hw1_absent()
    }
    async fn cpu_limits(&self) -> Result<CpuLimitsState> {
        hw1_absent()
    }
    async fn set_cpu_limits(&self, _: &CpuLimitsSet) -> Result<()> {
        hw1_absent()
    }
    async fn soc_balance(&self) -> Result<SocBalanceState> {
        hw1_absent()
    }
    async fn set_soc_balance(&self, _: u32, _: u32) -> Result<()> {
        hw1_absent()
    }
    async fn gpu_range(&self) -> Result<GpuRangeState> {
        hw1_absent()
    }
    async fn set_gpu_range(&self, _: u32, _: u32) -> Result<()> {
        hw1_absent()
    }
    async fn fan(&self) -> Result<FanState> {
        hw1_absent()
    }
    async fn set_fan(&self, _: &str) -> Result<()> {
        hw1_absent()
    }
    async fn charge_behaviour(&self) -> Result<ChargeBehaviourState> {
        hw1_absent()
    }
    async fn set_charge_behaviour(&self, _: &str) -> Result<()> {
        hw1_absent()
    }
    async fn package_power(&self) -> Result<PackagePower> {
        hw1_absent()
    }
}

/// hostd's shipped known-bad provider table (§4 "Revocation"): `(ProviderName, version range,
/// reason)`. The catalog can add entries but never remove these. Empty in this release.
pub const KNOWN_BAD_PROVIDERS: &[(&str, &str, &str)] = &[];

/// The catalog's provider revocations plus [`KNOWN_BAD_PROVIDERS`].
#[derive(Debug, Clone, Default)]
pub struct Revocations {
    catalog: Arc<RwLock<Vec<(String, semver::VersionReq)>>>,
}

impl Revocations {
    /// Replace the catalog's entries.
    pub fn set_catalog(&self, list: Vec<(String, semver::VersionReq)>) {
        *self.catalog.write().unwrap_or_else(|p| p.into_inner()) = list;
    }

    /// Is `(name, version)` revoked? An unparsable version is revoked when any entry names the
    /// provider (fail closed).
    pub fn is_revoked(&self, name: &str, version: &str) -> bool {
        let parsed = semver::Version::parse(version).ok();
        let hit = |req: &semver::VersionReq| match &parsed {
            Some(v) => bathys_proto::store::range_contains(req, v),
            None => true,
        };
        let shipped = KNOWN_BAD_PROVIDERS
            .iter()
            .any(|(n, r, _)| *n == name && semver::VersionReq::parse(r).map(|r| hit(&r)).unwrap_or(true));
        shipped || self.catalog.read().unwrap_or_else(|p| p.into_inner()).iter().any(|(n, r)| n == name && hit(r))
    }

    /// The predicate the Hw1 client takes.
    pub fn check(&self) -> RevocationCheck {
        let me = self.clone();
        Arc::new(move |n: &str, v: &str| me.is_revoked(n, v))
    }
}

/// Which family of backends runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Nothing connected (before start).
    Absent,
    /// In-memory fakes: hostd polls them for changes.
    Fake,
    /// D-Bus clients: hostd listens to signals.
    Bus,
}

/// The connected backends.
#[derive(Clone)]
pub struct Backends {
    /// steamos-manager (session bus).
    pub som: Arc<dyn HardwareControl>,
    /// power-profiles-daemon or tuned-ppd (system bus).
    pub energy: Arc<dyn EnergyControl>,
    /// The Hw1 provider (system bus).
    pub hw1: Arc<dyn Hw1Control>,
    /// gamescope looks.
    pub looks: LookBackend,
    /// BlueZ (system bus).
    pub bluetooth: Arc<dyn BluetoothControl>,
    /// logind (system bus).
    pub logind: Option<Logind>,
    /// The session bus.
    pub session: Option<Connection>,
    /// The system bus.
    pub system: Option<Connection>,
    /// The real Hw1 client (for its `Changed` stream).
    pub hw1_client: Option<Hw1Client>,
    /// The in-memory provider (polled for its change notices).
    pub fake_hw1: Option<FakeHw1>,
    /// The fake sleep source.
    pub fake_sleep: Option<FakeSleep>,
    /// Which family.
    pub kind: Kind,
}

impl std::fmt::Debug for Backends {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backends").field("kind", &self.kind).finish_non_exhaustive()
    }
}

impl Backends {
    /// Nothing connected: every knob `ENOTSUP`.
    pub fn absent() -> Backends {
        Backends {
            som: Arc::new(AbsentSom),
            energy: Arc::new(AbsentEnergy),
            hw1: Arc::new(AbsentHw1),
            looks: LookBackend::Gamescope(SessionPaths::default()),
            bluetooth: Arc::new(AbsentBluetooth),
            logind: None,
            session: None,
            system: None,
            hw1_client: None,
            fake_hw1: None,
            fake_sleep: None,
            kind: Kind::Absent,
        }
    }

    /// The backends for `cfg`. `gamescope` says where gamescope's session is found (its sockets'
    /// `XDG_RUNTIME_DIR` and the session's environment file).
    pub async fn connect(cfg: &HardwareConfig, revocations: &Revocations, gamescope: SessionPaths) -> Backends {
        match &cfg.backends {
            HardwareBackends::Fake { steamos, energy, hw1, looks, sleep, bluetooth } => Backends {
                som: Arc::new(steamos.clone()),
                energy: Arc::new(energy.clone()),
                hw1: match hw1 {
                    Some(h) => Arc::new(h.clone()),
                    None => Arc::new(AbsentHw1),
                },
                looks: LookBackend::Fixed(Arc::new(looks.clone())),
                bluetooth: Arc::new(bluetooth.clone()),
                logind: None,
                session: None,
                system: None,
                hw1_client: None,
                fake_hw1: hw1.clone(),
                fake_sleep: Some(sleep.clone()),
                kind: Kind::Fake,
            },
            HardwareBackends::System => {
                let session = timed(Connection::session()).await;
                let system = timed(Connection::system()).await;
                Self::on_buses(cfg, revocations, session, system, LookBackend::Gamescope(gamescope))
            }
            HardwareBackends::Buses { session, system, looks } => {
                let session = timed(address(session)).await;
                let system = timed(address(system)).await;
                let looks = match looks {
                    Some(l) => LookBackend::Fixed(Arc::new(l.clone())),
                    None => LookBackend::Gamescope(gamescope),
                };
                Self::on_buses(cfg, revocations, session, system, looks)
            }
        }
    }

    fn on_buses(
        cfg: &HardwareConfig,
        revocations: &Revocations,
        session: Option<Connection>,
        system: Option<Connection>,
        looks: LookBackend,
    ) -> Backends {
        let remote_dirs: Vec<PathBuf> =
            DEFAULT_REMOTE_CONFIG_DIRS.iter().map(|d| cfg.fs_root.join(d.trim_start_matches('/'))).collect();
        let som: Arc<dyn HardwareControl> = match &session {
            Some(s) => {
                let mut c = SteamOsManager::with_connection(s.clone())
                    .with_read_back(cfg.timing.read_back)
                    .with_remote_config_dirs(remote_dirs);
                if let Some(sys) = &system {
                    c = c.with_system_connection(sys.clone());
                }
                Arc::new(c)
            }
            None => {
                tracing::warn!("no session bus: steamos-manager knobs are unavailable");
                Arc::new(AbsentSom)
            }
        };
        let (energy, hw1, hw1_client, logind): (Arc<dyn EnergyControl>, Arc<dyn Hw1Control>, _, _) = match &system {
            Some(sys) => {
                let client = Hw1Client::with_connection(sys.clone()).with_revocation(revocations.check());
                (
                    Arc::new(PowerProfiles::with_connection(sys.clone())),
                    Arc::new(client.clone()),
                    Some(client),
                    Some(Logind::with_connection(sys.clone())),
                )
            }
            None => {
                tracing::warn!("no system bus: power-profiles-daemon, logind and Hw1 knobs are unavailable");
                (Arc::new(AbsentEnergy), Arc::new(AbsentHw1), None, None)
            }
        };
        let bluetooth: Arc<dyn BluetoothControl> = match &system {
            Some(sys) => Arc::new(Bluez::with_connection(sys.clone(), cfg.fs_root.clone())),
            None => Arc::new(AbsentBluetooth),
        };
        Backends {
            som,
            energy,
            hw1,
            looks,
            bluetooth,
            logind,
            session,
            system,
            hw1_client,
            fake_hw1: None,
            fake_sleep: None,
            kind: Kind::Bus,
        }
    }
}

async fn address(addr: &str) -> zbus::Result<Connection> {
    zbus::connection::Builder::address(addr)?.build().await
}

/// A bus connection within 5 s, or `None` (logged).
async fn timed(fut: impl std::future::Future<Output = zbus::Result<Connection>>) -> Option<Connection> {
    match tokio::time::timeout(std::time::Duration::from_secs(5), fut).await {
        Ok(Ok(c)) => Some(c),
        Ok(Err(e)) => {
            tracing::warn!(error = %e, "cannot connect to a D-Bus bus");
            None
        }
        Err(_) => {
            tracing::warn!("connecting to a D-Bus bus timed out");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revocations_cover_prereleases_and_never_shrink_the_shipped_table() {
        let r = Revocations::default();
        assert!(!r.is_revoked("oxp3-hw", "1.0.0"));
        r.set_catalog(vec![("oxp3-hw".into(), semver::VersionReq::parse("<1.2.1").unwrap())]);
        assert!(r.is_revoked("oxp3-hw", "1.2.0"));
        assert!(r.is_revoked("oxp3-hw", "1.2.1-beta.1"), "pre-releases by precedence");
        assert!(!r.is_revoked("oxp3-hw", "1.2.1"));
        assert!(!r.is_revoked("other-hw", "1.0.0"));
        assert!(r.is_revoked("oxp3-hw", "not-semver"), "fail closed");
        assert!((r.check())("oxp3-hw", "1.0.0"));
    }
}
