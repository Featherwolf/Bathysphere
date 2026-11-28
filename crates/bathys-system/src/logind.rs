// SPDX-License-Identifier: GPL-2.0-or-later
//! Read-only systemd-logind client: the seat0 active session, the user's display session and
//! `PrepareForSleep` (SPEC §11.2 "logind, system bus", §11.7, §10.1 kit v0).
//!
//! A Hw1 provider authorizes a caller only when its uid is the `User` of seat0's
//! `ActiveSession` with `Remote` false, `Class` `user` and `State` `active` (§11.7), and
//! power-profiles-daemon's polkit check for a `systemd --user` caller falls back to the
//! user's display session. [`LogindStatus`] reports exactly those facts for health (KC5 in
//! the design: "the seat0 check fails for hostd"), and [`Logind::sleep_events`] gives hostd
//! its resume trigger (§11.8 "resume (+3 s)").
//!
//! Only properties are read and one signal is received: no `Inhibit`, no session control.
//! The objects and properties are logind's documented D-Bus API (`org.freedesktop.login1(5)`):
//! `Seat.ActiveSession (so)`, `Session.{Id, User (uo), Name, Remote, Class, State, Type,
//! Active}`, `User.Display (so)`, `Manager.GetUser(u) -> o` and `Manager.PrepareForSleep(b)`.

use std::future::Future;
use std::time::Duration;

use futures_util::stream::BoxStream;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use zbus::proxy::CacheProperties;
use zbus::zvariant::OwnedObjectPath;
use zbus::Connection;

use crate::error::{Error, Result};

/// logind's bus name (system bus).
pub const BUS_NAME: &str = "org.freedesktop.login1";
/// The manager object.
pub const MANAGER_PATH: &str = "/org/freedesktop/login1";
/// seat0's object.
pub const SEAT0_PATH: &str = "/org/freedesktop/login1/seat/seat0";

#[zbus::proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait Manager {
    fn get_user(&self, uid: u32) -> zbus::Result<OwnedObjectPath>;
    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Seat",
    default_service = "org.freedesktop.login1"
)]
trait Seat {
    #[zbus(property)]
    fn active_session(&self) -> zbus::Result<(String, OwnedObjectPath)>;
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.Session",
    default_service = "org.freedesktop.login1"
)]
trait Session {
    #[zbus(property)]
    fn id(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn user(&self) -> zbus::Result<(u32, OwnedObjectPath)>;
    #[zbus(property)]
    fn name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn remote(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn class(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn state(&self) -> zbus::Result<String>;
    #[zbus(property, name = "Type")]
    fn session_type(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn active(&self) -> zbus::Result<bool>;
}

#[zbus::proxy(
    interface = "org.freedesktop.login1.User",
    default_service = "org.freedesktop.login1"
)]
trait User {
    #[zbus(property)]
    fn display(&self) -> zbus::Result<(String, OwnedObjectPath)>;
}

/// One logind session, as far as the §11.7 check needs it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    /// Session id (`1`, `c2`).
    pub id: String,
    /// The session's uid.
    pub uid: u32,
    /// The user name (reported to the owner only; health redacts it).
    pub user_name: String,
    /// `Remote` (an SSH or remote-desktop session).
    pub remote: bool,
    /// `Class`: `user`, `greeter`, `lock-screen`, `background`, ...
    pub class: String,
    /// `State`: `active`, `online` or `closing`.
    pub state: String,
    /// `Type`: `wayland`, `x11`, `tty`, `unspecified`, ...
    pub session_type: String,
    /// `Active`.
    pub active: bool,
}

impl SessionInfo {
    /// The §11.7 rule: a Hw1 provider accepts `uid` for this session.
    pub fn authorizes(&self, uid: u32) -> bool {
        uid != 0
            && self.uid == uid
            && !self.remote
            && self.class == "user"
            && self.state == "active"
    }
}

/// What health reports about logind for the user hostd runs as.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogindStatus {
    /// logind answers on the system bus.
    pub present: bool,
    /// seat0's active session, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seat0_active: Option<SessionInfo>,
    /// The user's `Display` session (polkit's fallback for `systemd --user` callers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_display: Option<SessionInfo>,
    /// The uid checked.
    pub uid: u32,
    /// A Hw1 provider would accept this uid now (seat0 rule, §11.7).
    pub provider_would_authorize: bool,
}

/// A `PrepareForSleep` signal: `true` before sleep, `false` after resume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepEvent {
    /// The system is about to sleep.
    Suspending,
    /// The system has resumed.
    Resumed,
}

/// Default per-call timeout.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// logind client on the system bus.
#[derive(Debug, Clone)]
pub struct Logind {
    conn: Connection,
    timeout: Duration,
}

impl Logind {
    /// Connect to the system bus.
    pub async fn connect() -> Result<Self> {
        Ok(Self::with_connection(Connection::system().await?))
    }

    /// Use an existing connection (tests use a private bus with a fake logind).
    pub fn with_connection(conn: Connection) -> Self {
        Logind {
            conn,
            timeout: DEFAULT_TIMEOUT,
        }
    }

    /// Change the per-call timeout (default 5 s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    async fn timed<T>(&self, what: &str, fut: impl Future<Output = zbus::Result<T>>) -> Result<T> {
        match tokio::time::timeout(self.timeout, fut).await {
            Ok(r) => r.map_err(Error::from),
            Err(_) => Err(Error::Timeout(format!("logind: {what}"))),
        }
    }

    async fn session_at(&self, path: OwnedObjectPath) -> Result<SessionInfo> {
        let p = SessionProxy::builder(&self.conn)
            .path(path)?
            .cache_properties(CacheProperties::No);
        let p = self.timed("session proxy", p.build()).await?;
        Ok(SessionInfo {
            id: self.timed("Session.Id", p.id()).await?,
            uid: self.timed("Session.User", p.user()).await?.0,
            user_name: self
                .timed("Session.Name", p.name())
                .await
                .unwrap_or_default(),
            remote: self.timed("Session.Remote", p.remote()).await?,
            class: self.timed("Session.Class", p.class()).await?,
            state: self.timed("Session.State", p.state()).await?,
            session_type: self
                .timed("Session.Type", p.session_type())
                .await
                .unwrap_or_default(),
            active: self
                .timed("Session.Active", p.active())
                .await
                .unwrap_or(false),
        })
    }

    /// seat0's `ActiveSession`, or `None` when the seat has none (`("", "/")`).
    pub async fn seat0_active_session(&self) -> Result<Option<SessionInfo>> {
        let seat = SeatProxy::builder(&self.conn)
            .path(SEAT0_PATH)?
            .cache_properties(CacheProperties::No);
        let seat = self.timed("seat proxy", seat.build()).await?;
        let (id, path) = self.timed("ActiveSession", seat.active_session()).await?;
        if id.is_empty() || path.as_str() == "/" {
            return Ok(None);
        }
        self.session_at(path).await.map(Some)
    }

    /// The `Display` session of the user `uid`, or `None`.
    pub async fn user_display(&self, uid: u32) -> Result<Option<SessionInfo>> {
        let m = ManagerProxy::builder(&self.conn).cache_properties(CacheProperties::No);
        let m = self.timed("manager proxy", m.build()).await?;
        let user_path = match self.timed("GetUser", m.get_user(uid)).await {
            Ok(p) => p,
            // No such user logged in (logind answers NoSuchUser): no display session.
            Err(Error::DBus(msg)) if msg.contains("NoSuchUser") => return Ok(None),
            Err(e) => return Err(e),
        };
        let u = UserProxy::builder(&self.conn)
            .path(user_path)?
            .cache_properties(CacheProperties::No);
        let u = self.timed("user proxy", u.build()).await?;
        let (id, path) = self.timed("Display", u.display()).await?;
        if id.is_empty() || path.as_str() == "/" {
            return Ok(None);
        }
        self.session_at(path).await.map(Some)
    }

    /// Everything health shows for `uid` (normally `getuid()`). A logind that is not there
    /// gives `present: false` rather than an error.
    pub async fn status(&self, uid: u32) -> Result<LogindStatus> {
        let seat0_active = match self.seat0_active_session().await {
            Ok(s) => s,
            Err(Error::Unsupported(_)) => {
                return Ok(LogindStatus {
                    present: false,
                    seat0_active: None,
                    user_display: None,
                    uid,
                    provider_would_authorize: false,
                })
            }
            Err(e) => return Err(e),
        };
        let user_display = self.user_display(uid).await.unwrap_or(None);
        Ok(LogindStatus {
            present: true,
            provider_would_authorize: seat0_active.as_ref().is_some_and(|s| s.authorizes(uid)),
            seat0_active,
            user_display,
            uid,
        })
    }

    /// `PrepareForSleep` as a stream (subscribed before this returns, so no signal sent
    /// after the call is missed).
    pub async fn sleep_events(&self) -> Result<BoxStream<'static, SleepEvent>> {
        let m = ManagerProxy::builder(&self.conn).cache_properties(CacheProperties::No);
        let m: ManagerProxy<'static> = self.timed("manager proxy", m.build()).await?;
        let stream = self
            .timed("subscribe PrepareForSleep", m.receive_prepare_for_sleep())
            .await?;
        Ok(stream
            .filter_map(|sig| async move {
                let start = sig.args().ok()?.start;
                Some(if start {
                    SleepEvent::Suspending
                } else {
                    SleepEvent::Resumed
                })
            })
            .boxed())
    }
}

/// The uid this process runs as.
pub fn current_uid() -> u32 {
    // SAFETY: getuid has no preconditions and cannot fail.
    unsafe { libc::getuid() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(uid: u32, remote: bool, class: &str, state: &str) -> SessionInfo {
        SessionInfo {
            id: "2".into(),
            uid,
            user_name: "deck".into(),
            remote,
            class: class.into(),
            state: state.into(),
            session_type: "wayland".into(),
            active: state == "active",
        }
    }

    #[test]
    fn seat0_rule() {
        assert!(session(1000, false, "user", "active").authorizes(1000));
        assert!(!session(1000, false, "user", "active").authorizes(1001));
        assert!(!session(0, false, "user", "active").authorizes(0));
        assert!(!session(1000, true, "user", "active").authorizes(1000));
        assert!(!session(1000, false, "greeter", "active").authorizes(1000));
        assert!(!session(1000, false, "user", "online").authorizes(1000));
    }
}
