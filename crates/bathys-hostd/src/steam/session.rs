// SPDX-License-Identifier: GPL-2.0-or-later
//! The user session over the session bus: `session.env.read`, `systemd.user.units` (§5.3) and
//! the `steam-launcher.service` restart of the §4 restart rule.
//!
//! [`UserSession`] is the seam: [`DbusUserSession`] talks to the systemd user manager
//! (`org.freedesktop.systemd1` on the session bus, read-only except `RestartUnit` of
//! `steam-launcher.service`), [`FakeUserSession`] is the in-memory fake. Everything is bounded
//! by a timeout; nothing here logs a value it read.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use async_trait::async_trait;
use zbus::proxy::CacheProperties;
use zbus::zvariant::OwnedObjectPath;
use zbus::Connection;

use bathys_proto::rpc::broker::{limits, EnvSource, UnitState};

use crate::types::{internal, rpc_err, ErrorCode, Manifest, RpcResult};

/// How long one session-bus exchange may take.
pub const BUS_TIMEOUT: Duration = Duration::from_secs(5);

/// The unit the restart rule restarts (§4).
pub const STEAM_LAUNCHER_UNIT: &str = "steam-launcher.service";

/// The user session.
#[async_trait]
pub trait UserSession: Send + Sync + std::fmt::Debug {
    /// The systemd user manager's environment (`KEY=VALUE` entries). `ENOTSUP` without a
    /// session bus.
    async fn environment(&self) -> RpcResult<Vec<String>>;

    /// `LoadState`, `ActiveState` and `UnitFileState` of `unit` as systemd reports them (a unit
    /// systemd cannot load reads `not-found`).
    async fn unit_state(&self, unit: &str) -> RpcResult<UnitState>;

    /// Restart `unit` (`RestartUnit(unit, "replace")`).
    async fn restart_unit(&self, unit: &str) -> RpcResult<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.systemd1.Manager",
    default_service = "org.freedesktop.systemd1",
    default_path = "/org/freedesktop/systemd1"
)]
trait Systemd1Manager {
    #[zbus(property)]
    fn environment(&self) -> zbus::Result<Vec<String>>;

    fn load_unit(&self, name: &str) -> zbus::Result<OwnedObjectPath>;

    fn restart_unit(&self, name: &str, mode: &str) -> zbus::Result<OwnedObjectPath>;
}

#[zbus::proxy(interface = "org.freedesktop.systemd1.Unit", default_service = "org.freedesktop.systemd1")]
trait Systemd1Unit {
    #[zbus(property)]
    fn load_state(&self) -> zbus::Result<String>;

    #[zbus(property)]
    fn active_state(&self) -> zbus::Result<String>;

    #[zbus(property)]
    fn unit_file_state(&self) -> zbus::Result<String>;
}

/// The systemd user manager on the session bus (or on an explicit bus address, for tests).
#[derive(Debug)]
pub struct DbusUserSession {
    address: Option<String>,
    conn: tokio::sync::Mutex<Option<Connection>>,
}

fn bus_err(what: &str, e: zbus::Error) -> crate::types::RpcError {
    match e {
        zbus::Error::MethodError(name, _, _) => internal(format!("{what}: {}", name.as_str())),
        zbus::Error::FDO(f) => internal(format!("{what}: {}", fdo_name(&f))),
        other => internal(format!("{what}: {other}")),
    }
}

fn fdo_name(e: &zbus::fdo::Error) -> &'static str {
    match e {
        zbus::fdo::Error::ServiceUnknown(_) | zbus::fdo::Error::NameHasNoOwner(_) => "the service is not running",
        zbus::fdo::Error::AccessDenied(_) => "access denied",
        zbus::fdo::Error::UnknownObject(_) | zbus::fdo::Error::UnknownMethod(_) => "not available",
        _ => "D-Bus error",
    }
}

async fn timed<T>(what: &str, f: impl std::future::Future<Output = zbus::Result<T>>) -> RpcResult<T> {
    match tokio::time::timeout(BUS_TIMEOUT, f).await {
        Ok(r) => r.map_err(|e| bus_err(what, e)),
        Err(_) => Err(rpc_err(ErrorCode::Etimedout, format!("{what}: the session bus did not answer"))),
    }
}

impl DbusUserSession {
    /// The session bus of this process (`DBUS_SESSION_BUS_ADDRESS`), connected on first use.
    pub fn session_bus() -> DbusUserSession {
        DbusUserSession { address: None, conn: tokio::sync::Mutex::new(None) }
    }

    /// A bus at `address` (tests: a private `dbus-daemon`).
    pub fn at_address(address: impl Into<String>) -> DbusUserSession {
        DbusUserSession { address: Some(address.into()), conn: tokio::sync::Mutex::new(None) }
    }

    async fn conn(&self) -> RpcResult<Connection> {
        let mut slot = self.conn.lock().await;
        if let Some(c) = slot.as_ref() {
            return Ok(c.clone());
        }
        let connect = async {
            match &self.address {
                Some(a) => zbus::connection::Builder::address(a.as_str())?.build().await,
                None => Connection::session().await,
            }
        };
        let c = match tokio::time::timeout(BUS_TIMEOUT, connect).await {
            Ok(Ok(c)) => c,
            Ok(Err(_)) => return Err(rpc_err(ErrorCode::Enotsup, "there is no session bus")),
            Err(_) => return Err(rpc_err(ErrorCode::Etimedout, "the session bus did not answer")),
        };
        *slot = Some(c.clone());
        Ok(c)
    }

    async fn manager(&self) -> RpcResult<Systemd1ManagerProxy<'static>> {
        let c = self.conn().await?;
        let b = Systemd1ManagerProxy::builder(&c).cache_properties(CacheProperties::No);
        timed("systemd user manager", b.build()).await
    }

    /// Forget the connection after a transport failure (the next call reconnects).
    async fn drop_conn(&self) {
        *self.conn.lock().await = None;
    }
}

#[async_trait]
impl UserSession for DbusUserSession {
    async fn environment(&self) -> RpcResult<Vec<String>> {
        let m = self.manager().await?;
        let r = timed("the user manager's environment", m.environment()).await;
        if r.is_err() {
            self.drop_conn().await;
        }
        r
    }

    async fn unit_state(&self, unit: &str) -> RpcResult<UnitState> {
        let m = self.manager().await?;
        let path = match tokio::time::timeout(BUS_TIMEOUT, m.load_unit(unit)).await {
            Ok(Ok(p)) => p,
            // systemd answers NoSuchUnit (or InvalidArgs for a name it cannot load): report it as
            // systemctl does, not as a failure of the whole call.
            Ok(Err(zbus::Error::MethodError(name, _, _))) => {
                let load = if name.as_str().ends_with("NoSuchUnit") { "not-found" } else { "error" };
                return Ok(UnitState {
                    unit: unit.to_owned(),
                    load: load.into(),
                    active: "inactive".into(),
                    file: String::new(),
                });
            }
            Ok(Err(e)) => {
                self.drop_conn().await;
                return Err(bus_err("LoadUnit", e));
            }
            Err(_) => return Err(rpc_err(ErrorCode::Etimedout, "the session bus did not answer")),
        };
        let c = self.conn().await?;
        let b = Systemd1UnitProxy::builder(&c)
            .path(path)
            .map_err(|e| internal(format!("unit path: {e}")))?
            .cache_properties(CacheProperties::No);
        let u = timed("unit", b.build()).await?;
        let load = timed("LoadState", u.load_state()).await?;
        let active = timed("ActiveState", u.active_state()).await?;
        // UnitFileState is empty for units without a file (transient, generated, not found).
        let file = u.unit_file_state().await.unwrap_or_default();
        Ok(UnitState { unit: unit.to_owned(), load, active, file })
    }

    async fn restart_unit(&self, unit: &str) -> RpcResult<()> {
        let m = self.manager().await?;
        timed("RestartUnit", m.restart_unit(unit, "replace")).await.map(|_| ())
    }
}

/// In-memory user session.
#[derive(Debug, Default)]
pub struct FakeUserSession {
    /// `KEY=VALUE` entries; `None` = no session bus (`ENOTSUP`).
    pub env: Mutex<Option<Vec<String>>>,
    /// Known units (anything else reads `not-found`).
    pub units: Mutex<BTreeMap<String, UnitState>>,
    /// Units restarted so far.
    pub restarts: Mutex<Vec<String>>,
}

impl FakeUserSession {
    /// A session with this environment and these units.
    pub fn with(env: &[&str], units: &[UnitState]) -> FakeUserSession {
        FakeUserSession {
            env: Mutex::new(Some(env.iter().map(|s| (*s).to_owned()).collect())),
            units: Mutex::new(units.iter().map(|u| (u.unit.clone(), u.clone())).collect()),
            restarts: Mutex::new(Vec::new()),
        }
    }

    /// The units restarted so far.
    pub fn restarted(&self) -> Vec<String> {
        self.restarts.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

#[async_trait]
impl UserSession for FakeUserSession {
    async fn environment(&self) -> RpcResult<Vec<String>> {
        self.env
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or_else(|| rpc_err(ErrorCode::Enotsup, "there is no session bus"))
    }

    async fn unit_state(&self, unit: &str) -> RpcResult<UnitState> {
        Ok(self.units.lock().unwrap_or_else(|p| p.into_inner()).get(unit).cloned().unwrap_or_else(|| UnitState {
            unit: unit.to_owned(),
            load: "not-found".into(),
            active: "inactive".into(),
            file: String::new(),
        }))
    }

    async fn restart_unit(&self, unit: &str) -> RpcResult<()> {
        let known = self.units.lock().unwrap_or_else(|p| p.into_inner()).get(unit).is_some_and(|u| u.load == "loaded");
        if !known {
            return Err(internal("RestartUnit: org.freedesktop.systemd1.NoSuchUnit"));
        }
        self.restarts.lock().unwrap_or_else(|p| p.into_inner()).push(unit.to_owned());
        Ok(())
    }
}

/// The declared names among `entries` (`KEY=VALUE`), values over 4 KiB left out (§5.3).
pub fn pick_env(entries: &[String], declared: &[String]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for e in entries {
        let Some((k, v)) = e.split_once('=') else { continue };
        if declared.iter().any(|d| d == k) && v.len() <= limits::ENV_VALUE_MAX_BYTES {
            // The last assignment wins, as in a process environment read by getenv.
            out.insert(k.to_owned(), v.to_owned());
        }
    }
    out
}

/// `session.env.read`: `steam_env` is the running Steam client's environment (`None` when Steam
/// is not running).
pub async fn env_read(
    session: &dyn UserSession,
    manifest: &Manifest,
    source: EnvSource,
    steam_env: impl std::future::Future<Output = Option<Vec<String>>>,
) -> RpcResult<BTreeMap<String, String>> {
    let entries = match source {
        EnvSource::Session => session.environment().await?,
        EnvSource::Steam => steam_env.await.ok_or_else(|| rpc_err(ErrorCode::Enoent, "Steam is not running"))?,
    };
    Ok(pick_env(&entries, &manifest.env_read))
}

/// `systemd.user.units`: one entry per declared unit, in manifest order.
pub async fn units(session: &dyn UserSession, manifest: &Manifest) -> RpcResult<Vec<UnitState>> {
    let mut out = Vec::with_capacity(manifest.user_units.len());
    for u in &manifest.user_units {
        out.push(session.unit_state(u).await?);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_filter() {
        let entries = vec![
            "VK_DRIVER_FILES=/a.json".to_owned(),
            "HOME=/home/x".to_owned(),
            format!("BIG={}", "x".repeat(4097)),
            "NOEQUALS".to_owned(),
            "VK_DRIVER_FILES=/b.json".to_owned(),
        ];
        let declared = vec!["VK_DRIVER_FILES".to_owned(), "BIG".to_owned(), "UNSET".to_owned()];
        let got = pick_env(&entries, &declared);
        assert_eq!(got.len(), 1);
        assert_eq!(got["VK_DRIVER_FILES"], "/b.json");
    }

    #[tokio::test]
    async fn fake_session_units_and_restarts() {
        let f = FakeUserSession::with(
            &["A=1"],
            &[UnitState {
                unit: STEAM_LAUNCHER_UNIT.into(),
                load: "loaded".into(),
                active: "active".into(),
                file: "static".into(),
            }],
        );
        assert_eq!(f.unit_state("x.service").await.unwrap().load, "not-found");
        assert_eq!(f.unit_state(STEAM_LAUNCHER_UNIT).await.unwrap().active, "active");
        f.restart_unit(STEAM_LAUNCHER_UNIT).await.unwrap();
        assert!(f.restart_unit("x.service").await.is_err());
        assert_eq!(f.restarted(), [STEAM_LAUNCHER_UNIT]);
        let none = FakeUserSession::default();
        assert_eq!(none.environment().await.unwrap_err().code, ErrorCode::Enotsup);
    }
}
