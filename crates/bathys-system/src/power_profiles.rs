// SPDX-License-Identifier: GPL-2.0-or-later
//! The coarse energy mode through power-profiles-daemon or tuned-ppd holds (SPEC §5.3
//! `system.energy.*`, §11.2 knob `energy`).
//!
//! # What the daemons do (verified in their sources)
//!
//! Both serve `org.freedesktop.UPower.PowerProfiles` at `/org/freedesktop/UPower/PowerProfiles`
//! on the system bus (power-profiles-daemon `1a151cc`, `src/power-profiles-daemon.c`; tuned
//! `tuned/ppd/controller.py`):
//!
//! - `HoldProfile(s profile, s reason, s application_id) -> u cookie` accepts only
//!   `performance` and `power-saver` (and only an available one), else `InvalidArgs`
//!   (tuned: a plain `DBusException`). The hold belongs to the caller's unique bus name: the
//!   daemon watches it and releases every hold of a name that vanishes (PPD
//!   `holder_disappeared`, tuned `watch_name_owner`). While any `power-saver` hold exists it
//!   wins over `performance` holds (PPD `effective_hold_profile`); with no hold left the
//!   daemon returns to the last profile the user selected.
//! - `ReleaseProfile(u cookie)`: an unknown cookie is `InvalidArgs` (tuned also refuses a
//!   cookie of another caller).
//! - Setting `ActiveProfile` (the user's choice) releases every hold in both daemons and
//!   is persisted by them, which is why hostd never sets it for a plugin.
//! - `ActiveProfileHolds` lists `{ApplicationId, Profile, Reason}` per hold (no cookie);
//!   `Profiles` lists `{Profile, Driver, ...}`; tuned-ppd's `Driver` is `tuned`, which is how
//!   [`EnergyDaemon::TunedPpd`] is told apart. `PerformanceDegraded` is a reason or `""`.
//! - Holding is polkit action `org.freedesktop.UPower.PowerProfiles.hold-profile`
//!   (`allow_active=yes`); a refusal is reported as [`Error::NotAuthorized`] (`ENOTSUP`: not
//!   available to hostd), as SPEC §5.3 asks.
//!
//! # Holds per plugin
//!
//! [`PowerProfiles`] keeps one hold per application id (hostd passes the plugin id), all on
//! its own connection, so every hold ends when hostd's connection does.
//! [`EnergyControl::set_energy`] with `power-saver` or `performance` takes the new hold
//! before releasing the old one (the profile never flips back in between); `balanced`
//! releases it. A hold the daemon dropped on its own (the user picked a profile) is noticed
//! by its absence from `ActiveProfileHolds` and forgotten.
//!
//! After a hold, `ActiveProfile` is read back: when another application's `power-saver`
//! hold keeps the daemon from switching to `performance`, the new hold is released again
//! and the call fails with [`Error::Busy`] naming that application.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use zbus::names::BusName;
use zbus::proxy::CacheProperties;
use zbus::zvariant::OwnedValue;
use zbus::Connection;

use crate::error::{Error, Result};

/// Bus name (system bus) of power-profiles-daemon and tuned-ppd.
pub const BUS_NAME: &str = "org.freedesktop.UPower.PowerProfiles";
/// Object path.
pub const PATH: &str = "/org/freedesktop/UPower/PowerProfiles";
/// Interface name.
pub const INTERFACE: &str = "org.freedesktop.UPower.PowerProfiles";
/// The profile that releases a plugin's hold.
pub const BALANCED: &str = "balanced";
/// The profiles a hold can ask for.
pub const HOLDABLE: [&str; 2] = ["power-saver", "performance"];

#[zbus::proxy(
    interface = "org.freedesktop.UPower.PowerProfiles",
    default_service = "org.freedesktop.UPower.PowerProfiles",
    default_path = "/org/freedesktop/UPower/PowerProfiles"
)]
trait PowerProfilesDbus {
    fn hold_profile(&self, profile: &str, reason: &str, application_id: &str) -> zbus::Result<u32>;
    fn release_profile(&self, cookie: u32) -> zbus::Result<()>;
    #[zbus(property)]
    fn active_profile(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn profiles(&self) -> zbus::Result<Vec<HashMap<String, OwnedValue>>>;
    #[zbus(property)]
    fn performance_degraded(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn active_profile_holds(&self) -> zbus::Result<Vec<HashMap<String, OwnedValue>>>;
    #[zbus(property)]
    fn version(&self) -> zbus::Result<String>;
}

/// Which daemon serves the name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnergyDaemon {
    /// power-profiles-daemon (SPEC §5.3 backend id `ppd`).
    #[serde(rename = "ppd")]
    PowerProfilesDaemon,
    /// tuned's PPD compatibility daemon (backend id `tuned-ppd`).
    #[serde(rename = "tuned-ppd")]
    TunedPpd,
}

impl EnergyDaemon {
    /// The SPEC §5.3 `system.hardware.get` backend id.
    pub fn backend_id(self) -> &'static str {
        match self {
            EnergyDaemon::PowerProfilesDaemon => "ppd",
            EnergyDaemon::TunedPpd => "tuned-ppd",
        }
    }

    /// The co-writer name a Hw1 provider uses in `busy:` reasons.
    pub fn cowriter_name(self) -> &'static str {
        match self {
            EnergyDaemon::PowerProfilesDaemon => "power-profiles-daemon",
            EnergyDaemon::TunedPpd => "tuned-ppd",
        }
    }
}

/// What [`EnergyControl::probe`] found.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnergyProbe {
    /// The name has an owner (or is activatable).
    pub present: bool,
    /// Which daemon, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon: Option<EnergyDaemon>,
    /// Its `Version` property.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Profile names, in the daemon's order.
    pub profiles: Vec<String>,
}

/// `system.energy.get` result: `{profile, available, held, degraded?}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnergyState {
    /// `ActiveProfile`.
    pub profile: String,
    /// The daemon's profiles.
    pub available: Vec<String>,
    /// Whether this application id holds a profile now.
    pub held: bool,
    /// `PerformanceDegraded` when not empty.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub degraded: Option<String>,
}

/// One entry of `ActiveProfileHolds`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileHold {
    /// Who asked (hostd passes the plugin id).
    pub application_id: String,
    /// `performance` or `power-saver`.
    pub profile: String,
    /// The reason given.
    pub reason: String,
}

/// The `energy` knob. Implemented by [`PowerProfiles`] (real) and [`FakePowerProfiles`].
#[async_trait]
pub trait EnergyControl: Send + Sync {
    /// Whether a daemon is there, which, and its profiles.
    async fn probe(&self) -> Result<EnergyProbe>;
    /// `system.energy.get` for `application_id`.
    async fn energy(&self, application_id: &str) -> Result<EnergyState>;
    /// `system.energy.set`: `power-saver` or `performance` holds it for `application_id`,
    /// `balanced` releases that hold. `profile` must be one of the daemon's profiles.
    async fn set_energy(&self, application_id: &str, profile: &str, reason: &str) -> Result<()>;
    /// Release `application_id`'s hold, if any (lease end).
    async fn release(&self, application_id: &str) -> Result<()>;
    /// Release every hold this client took (safe mode, shutdown).
    async fn release_all(&self) -> Result<()>;
    /// `ActiveProfileHolds`: every application's holds, ours and others'.
    async fn holds(&self) -> Result<Vec<ProfileHold>>;
}

/// Default per-call timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
struct OurHold {
    cookie: u32,
    profile: String,
}

/// power-profiles-daemon / tuned-ppd client on the system bus. Clones share their holds.
#[derive(Debug, Clone)]
pub struct PowerProfiles {
    conn: Connection,
    timeout: Duration,
    holds: Arc<Mutex<HashMap<String, OurHold>>>,
}

fn str_of(map: &HashMap<String, OwnedValue>, key: &str) -> String {
    map.get(key)
        .and_then(|v| String::try_from(v.try_clone().ok()?).ok())
        .unwrap_or_default()
}

impl PowerProfiles {
    /// Connect to the system bus.
    pub async fn connect() -> Result<Self> {
        Ok(Self::with_connection(Connection::system().await?))
    }

    /// Use an existing connection (tests use a private bus). Holds live as long as it does.
    pub fn with_connection(conn: Connection) -> Self {
        PowerProfiles {
            conn,
            timeout: DEFAULT_TIMEOUT,
            holds: Arc::default(),
        }
    }

    /// Change the per-call timeout (default 5 s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, OurHold>> {
        self.holds.lock().unwrap_or_else(|p| p.into_inner())
    }

    async fn timed<T>(&self, what: &str, fut: impl Future<Output = zbus::Result<T>>) -> Result<T> {
        match tokio::time::timeout(self.timeout, fut).await {
            Ok(r) => r.map_err(map_error),
            Err(_) => Err(Error::Timeout(format!("power-profiles-daemon: {what}"))),
        }
    }

    async fn proxy(&self) -> Result<PowerProfilesDbusProxy<'_>> {
        let b = PowerProfilesDbusProxy::builder(&self.conn).cache_properties(CacheProperties::No);
        self.timed("proxy", b.build()).await
    }

    async fn present(&self) -> Result<bool> {
        let dbus = self
            .timed("bus proxy", zbus::fdo::DBusProxy::new(&self.conn))
            .await?;
        let name = BusName::try_from(BUS_NAME).map_err(|e| Error::DBus(e.to_string()))?;
        self.timed("NameHasOwner", async {
            dbus.name_has_owner(name).await.map_err(zbus::Error::from)
        })
        .await
    }

    async fn require(&self) -> Result<PowerProfilesDbusProxy<'_>> {
        if !self.present().await? {
            return Err(Error::unsupported(
                "power-profiles-daemon (or tuned-ppd) is not running",
            ));
        }
        self.proxy().await
    }

    async fn profile_names(&self, p: &PowerProfilesDbusProxy<'_>) -> Result<(Vec<String>, bool)> {
        let profiles = self.timed("Profiles", p.profiles()).await?;
        let tuned = profiles.iter().any(|m| str_of(m, "Driver") == "tuned");
        Ok((
            profiles.iter().map(|m| str_of(m, "Profile")).collect(),
            tuned,
        ))
    }

    async fn holds_of(&self, p: &PowerProfilesDbusProxy<'_>) -> Result<Vec<ProfileHold>> {
        Ok(self
            .timed("ActiveProfileHolds", p.active_profile_holds())
            .await?
            .iter()
            .map(|m| ProfileHold {
                application_id: str_of(m, "ApplicationId"),
                profile: str_of(m, "Profile"),
                reason: str_of(m, "Reason"),
            })
            .collect())
    }

    /// Forget our hold for `application_id` if the daemon no longer lists it.
    fn reconcile(&self, application_id: &str, listed: &[ProfileHold]) -> Option<OurHold> {
        let mut ours = self.lock();
        let hold = ours.get(application_id).cloned()?;
        let still = listed
            .iter()
            .any(|h| h.application_id == application_id && h.profile == hold.profile);
        if still {
            Some(hold)
        } else {
            ours.remove(application_id);
            None
        }
    }

    async fn release_cookie(&self, p: &PowerProfilesDbusProxy<'_>, cookie: u32) -> Result<()> {
        match self
            .timed("ReleaseProfile", p.release_profile(cookie))
            .await
        {
            // Already released by the daemon (the user picked a profile): fine.
            Err(Error::InvalidArgument(_)) => Ok(()),
            other => other,
        }
    }
}

/// D-Bus errors of these daemons → crate errors; a polkit refusal is "not available to hostd".
fn map_error(e: zbus::Error) -> Error {
    match Error::from(e) {
        Error::PermissionDenied(msg) => Error::NotAuthorized(format!(
            "power-profiles-daemon did not authorize hostd: {msg}"
        )),
        // tuned-ppd raises plain DBusExceptions for invalid profiles and cookies.
        Error::DBus(msg) if msg.contains("may be held") || msg.contains("No active hold") => {
            Error::invalid(msg)
        }
        other => other,
    }
}

#[async_trait]
impl EnergyControl for PowerProfiles {
    async fn probe(&self) -> Result<EnergyProbe> {
        if !self.present().await? {
            return Ok(EnergyProbe::default());
        }
        let p = self.proxy().await?;
        let (profiles, tuned) = self.profile_names(&p).await?;
        let version = self.timed("Version", p.version()).await.ok();
        Ok(EnergyProbe {
            present: true,
            daemon: Some(if tuned {
                EnergyDaemon::TunedPpd
            } else {
                EnergyDaemon::PowerProfilesDaemon
            }),
            version,
            profiles,
        })
    }

    async fn energy(&self, application_id: &str) -> Result<EnergyState> {
        let p = self.require().await?;
        let (available, _) = self.profile_names(&p).await?;
        let profile = self.timed("ActiveProfile", p.active_profile()).await?;
        let degraded = self
            .timed("PerformanceDegraded", p.performance_degraded())
            .await
            .unwrap_or_default();
        let listed = self.holds_of(&p).await?;
        let held = self.reconcile(application_id, &listed).is_some();
        Ok(EnergyState {
            profile,
            available,
            held,
            degraded: (!degraded.is_empty()).then_some(degraded),
        })
    }

    async fn set_energy(&self, application_id: &str, profile: &str, reason: &str) -> Result<()> {
        let p = self.require().await?;
        let (available, _) = self.profile_names(&p).await?;
        if !available.iter().any(|a| a == profile) {
            return Err(Error::invalid(format!(
                "energy profile {profile:?} not in {available:?}"
            )));
        }
        let listed = self.holds_of(&p).await?;
        let previous = self.reconcile(application_id, &listed);
        if profile == BALANCED {
            if let Some(h) = previous {
                self.release_cookie(&p, h.cookie).await?;
                self.lock().remove(application_id);
            }
            return Ok(());
        }
        if !HOLDABLE.contains(&profile) {
            return Err(Error::invalid(format!(
                "energy profile {profile:?} cannot be held (only {HOLDABLE:?}, or {BALANCED:?} to release)"
            )));
        }
        if previous.as_ref().is_some_and(|h| h.profile == profile) {
            return Ok(());
        }
        let cookie = self
            .timed(
                "HoldProfile",
                p.hold_profile(profile, reason, application_id),
            )
            .await?;
        // Read back: another application's power-saver hold beats our performance hold.
        let active = self.timed("ActiveProfile", p.active_profile()).await?;
        if active != profile {
            let _ = self.release_cookie(&p, cookie).await;
            let others = self
                .holds_of(&p)
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|h| h.application_id != application_id && h.profile == active)
                .map(|h| h.application_id)
                .collect::<Vec<_>>();
            return Err(Error::busy(format!(
                "not applied: the energy profile stays {active:?} (held by {})",
                if others.is_empty() {
                    "the daemon".to_string()
                } else {
                    others.join(", ")
                }
            )));
        }
        if let Some(h) = previous {
            self.release_cookie(&p, h.cookie).await?;
        }
        self.lock().insert(
            application_id.to_string(),
            OurHold {
                cookie,
                profile: profile.to_string(),
            },
        );
        Ok(())
    }

    async fn release(&self, application_id: &str) -> Result<()> {
        let Some(hold) = self.lock().remove(application_id) else {
            return Ok(());
        };
        if !self.present().await? {
            return Ok(());
        }
        let p = self.proxy().await?;
        self.release_cookie(&p, hold.cookie).await
    }

    async fn release_all(&self) -> Result<()> {
        let all: Vec<OurHold> = self.lock().drain().map(|(_, h)| h).collect();
        if all.is_empty() || !self.present().await? {
            return Ok(());
        }
        let p = self.proxy().await?;
        for h in all {
            self.release_cookie(&p, h.cookie).await?;
        }
        Ok(())
    }

    async fn holds(&self) -> Result<Vec<ProfileHold>> {
        let p = self.require().await?;
        self.holds_of(&p).await
    }
}

// ---- in-memory fake ----------------------------------------------------------------

#[derive(Debug)]
struct FakeState {
    present: bool,
    daemon: EnergyDaemon,
    profiles: Vec<String>,
    /// The user's last choice (what the daemon returns to with no holds).
    selected: String,
    /// (cookie, hold, taken through this client), in creation order.
    holds: Vec<(u32, ProfileHold, bool)>,
    next_cookie: u32,
    degraded: String,
    authorized: bool,
}

/// In-memory power-profiles-daemon with the daemon's hold rules (power-saver wins, no holds →
/// the selected profile, a user choice drops every hold).
#[derive(Debug, Clone)]
pub struct FakePowerProfiles {
    state: Arc<Mutex<FakeState>>,
}

impl Default for FakePowerProfiles {
    fn default() -> Self {
        Self::new()
    }
}

impl FakePowerProfiles {
    /// A running power-profiles-daemon with `power-saver`, `balanced`, `performance`,
    /// selected `balanced`.
    pub fn new() -> Self {
        FakePowerProfiles {
            state: Arc::new(Mutex::new(FakeState {
                present: true,
                daemon: EnergyDaemon::PowerProfilesDaemon,
                profiles: ["power-saver", "balanced", "performance"]
                    .map(String::from)
                    .to_vec(),
                selected: BALANCED.into(),
                holds: Vec::new(),
                next_cookie: 1,
                degraded: String::new(),
                authorized: true,
            })),
        }
    }

    /// No daemon at all.
    pub fn absent() -> Self {
        let f = Self::new();
        f.lock().present = false;
        f
    }

    fn lock(&self) -> MutexGuard<'_, FakeState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Present as tuned-ppd instead.
    pub fn as_tuned(self) -> Self {
        self.lock().daemon = EnergyDaemon::TunedPpd;
        self
    }

    /// Refuse holds (polkit says no).
    pub fn set_authorized(&self, yes: bool) {
        self.lock().authorized = yes;
    }

    /// Set `PerformanceDegraded`.
    pub fn set_degraded(&self, reason: &str) {
        self.lock().degraded = reason.to_string();
    }

    /// Another application takes a hold (CachyOS game-performance, GNOME).
    pub fn foreign_hold(&self, application_id: &str, profile: &str) -> u32 {
        let mut s = self.lock();
        let cookie = s.next_cookie;
        s.next_cookie += 1;
        s.holds.push((
            cookie,
            ProfileHold {
                application_id: application_id.into(),
                profile: profile.into(),
                reason: String::new(),
            },
            false,
        ));
        cookie
    }

    /// The user picks a profile in their desktop: every hold ends.
    pub fn user_selects(&self, profile: &str) {
        let mut s = self.lock();
        s.selected = profile.to_string();
        s.holds.clear();
    }

    /// The profile the daemon applies now.
    pub fn active(&self) -> String {
        let s = self.lock();
        Self::effective(&s)
    }

    fn effective(s: &FakeState) -> String {
        if s.holds.iter().any(|(_, h, _)| h.profile == "power-saver") {
            "power-saver".into()
        } else if let Some((_, h, _)) = s.holds.last() {
            h.profile.clone()
        } else {
            s.selected.clone()
        }
    }

    fn require(s: &FakeState) -> Result<()> {
        if s.present {
            Ok(())
        } else {
            Err(Error::unsupported(
                "power-profiles-daemon (or tuned-ppd) is not running",
            ))
        }
    }
}

#[async_trait]
impl EnergyControl for FakePowerProfiles {
    async fn probe(&self) -> Result<EnergyProbe> {
        let s = self.lock();
        if !s.present {
            return Ok(EnergyProbe::default());
        }
        Ok(EnergyProbe {
            present: true,
            daemon: Some(s.daemon),
            version: Some("0.30".into()),
            profiles: s.profiles.clone(),
        })
    }

    async fn energy(&self, application_id: &str) -> Result<EnergyState> {
        let s = self.lock();
        Self::require(&s)?;
        Ok(EnergyState {
            profile: Self::effective(&s),
            available: s.profiles.clone(),
            held: s
                .holds
                .iter()
                .any(|(_, h, ours)| *ours && h.application_id == application_id),
            degraded: (!s.degraded.is_empty()).then(|| s.degraded.clone()),
        })
    }

    async fn set_energy(&self, application_id: &str, profile: &str, reason: &str) -> Result<()> {
        let mut s = self.lock();
        Self::require(&s)?;
        if !s.profiles.iter().any(|p| p == profile) {
            return Err(Error::invalid(format!(
                "energy profile {profile:?} not in {:?}",
                s.profiles
            )));
        }
        let previous = s
            .holds
            .iter()
            .position(|(_, h, ours)| *ours && h.application_id == application_id);
        if profile == BALANCED {
            if let Some(i) = previous {
                s.holds.remove(i);
            }
            return Ok(());
        }
        if !HOLDABLE.contains(&profile) {
            return Err(Error::invalid(format!(
                "energy profile {profile:?} cannot be held"
            )));
        }
        if !s.authorized {
            return Err(Error::NotAuthorized(
                "power-profiles-daemon did not authorize hostd".into(),
            ));
        }
        if previous.is_some_and(|i| s.holds[i].1.profile == profile) {
            return Ok(());
        }
        let cookie = s.next_cookie;
        s.next_cookie += 1;
        s.holds.push((
            cookie,
            ProfileHold {
                application_id: application_id.into(),
                profile: profile.into(),
                reason: reason.into(),
            },
            true,
        ));
        if Self::effective(&s) != profile {
            s.holds.retain(|(c, _, _)| *c != cookie);
            return Err(Error::busy(format!(
                "not applied: the energy profile stays {:?}",
                Self::effective(&s)
            )));
        }
        if let Some(i) = previous {
            s.holds.remove(i);
        }
        Ok(())
    }

    async fn release(&self, application_id: &str) -> Result<()> {
        self.lock()
            .holds
            .retain(|(_, h, ours)| !*ours || h.application_id != application_id);
        Ok(())
    }

    async fn release_all(&self) -> Result<()> {
        self.lock().holds.retain(|(_, _, ours)| !*ours);
        Ok(())
    }

    async fn holds(&self) -> Result<Vec<ProfileHold>> {
        let s = self.lock();
        Self::require(&s)?;
        Ok(s.holds.iter().map(|(_, h, _)| h.clone()).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn fake_follows_the_daemons_rules() {
        let ppd = FakePowerProfiles::new();
        let probe = ppd.probe().await.unwrap();
        assert_eq!(probe.daemon, Some(EnergyDaemon::PowerProfilesDaemon));
        assert_eq!(
            ppd.set_energy("p", "turbo", "r").await.unwrap_err().code(),
            "EINVAL"
        );
        ppd.set_energy("p", "performance", "r").await.unwrap();
        let st = ppd.energy("p").await.unwrap();
        assert_eq!((st.profile.as_str(), st.held), ("performance", true));
        assert!(!ppd.energy("other").await.unwrap().held);
        // Switch without passing through balanced.
        ppd.set_energy("p", "power-saver", "r").await.unwrap();
        assert_eq!(ppd.holds().await.unwrap().len(), 1);
        ppd.set_energy("p", "balanced", "r").await.unwrap();
        let st = ppd.energy("p").await.unwrap();
        assert_eq!((st.profile.as_str(), st.held), ("balanced", false));
        // A foreign power-saver hold beats ours: EBUSY, and our hold is not left behind.
        ppd.foreign_hold("org.gnome.Settings", "power-saver");
        let err = ppd.set_energy("p", "performance", "r").await.unwrap_err();
        assert_eq!(err.code(), "EBUSY");
        assert!(!ppd.energy("p").await.unwrap().held);
        // The user's choice ends every hold.
        ppd.user_selects("performance");
        assert!(ppd.holds().await.unwrap().is_empty());
        ppd.set_authorized(false);
        let err = ppd.set_energy("p", "power-saver", "r").await.unwrap_err();
        assert!(matches!(err, Error::NotAuthorized(_)), "{err}");
        assert_eq!(err.code(), "ENOTSUP");
        let absent = FakePowerProfiles::absent();
        assert!(!absent.probe().await.unwrap().present);
        assert_eq!(absent.energy("p").await.unwrap_err().code(), "ENOTSUP");
        assert_eq!(
            FakePowerProfiles::new()
                .as_tuned()
                .probe()
                .await
                .unwrap()
                .daemon,
            Some(EnergyDaemon::TunedPpd)
        );
    }

    #[test]
    fn json_shape() {
        let st = EnergyState {
            profile: "balanced".into(),
            available: vec!["balanced".into()],
            held: false,
            degraded: None,
        };
        assert_eq!(
            serde_json::to_value(&st).unwrap(),
            serde_json::json!({"profile": "balanced", "available": ["balanced"], "held": false})
        );
        assert_eq!(
            serde_json::to_value(EnergyDaemon::TunedPpd).unwrap(),
            serde_json::json!("tuned-ppd")
        );
    }
}
