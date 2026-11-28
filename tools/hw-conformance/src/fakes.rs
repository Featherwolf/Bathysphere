// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! The system services a provider talks to, faked on the private bus:
//!
//! - **logind** (`org.freedesktop.login1`): seat0 with an `ActiveSession`, sessions with
//!   `User`, `Remote`, `Class`, `State`, `Type`, `Active`, users with `Display`,
//!   `Manager.{GetSession, GetSeat, GetUser, ListSessions, Inhibit, ListInhibitors}` and the
//!   `PrepareForSleep` signal. `Inhibit` hands out the write end of a pipe and keeps the read
//!   end, so the suite sees when the provider drops an inhibitor (as logind does).
//! - **power-profiles-daemon** or **tuned-ppd**: the name `org.freedesktop.UPower.PowerProfiles`
//!   (tuned-ppd also owns `com.redhat.tuned`) with its read properties.
//! - **PowerStation**: the name `org.shadowblip.PowerStation`.
//! - **systemd** (`org.freedesktop.systemd1`): `ListUnits` and `ListUnitsByPatterns`, which
//!   list `hhd.service` as active when the scenario says hhd runs.

use std::collections::{BTreeMap, HashMap};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex, MutexGuard};

use zbus::object_server::SignalEmitter;
use zbus::zvariant::{self, ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{fdo, Connection};

/// One logind session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    /// uid.
    pub uid: u32,
    /// `Remote`.
    pub remote: bool,
    /// `Class`.
    pub class: String,
    /// `State`.
    pub state: String,
    /// `Type`.
    pub kind: String,
}

impl Session {
    /// An active local Game Mode session of `uid`.
    pub fn local(uid: u32) -> Self {
        Session {
            uid,
            remote: false,
            class: "user".into(),
            state: "active".into(),
            kind: "wayland".into(),
        }
    }
}

/// A delay or block inhibitor somebody took.
#[derive(Debug)]
pub struct Inhibitor {
    /// What, who, why, mode.
    pub what: String,
    /// Who.
    pub who: String,
    /// Why.
    pub why: String,
    /// `delay` or `block`.
    pub mode: String,
    read_end: OwnedFd,
}

impl Inhibitor {
    /// The holder still has the descriptor open.
    pub fn alive(&self) -> bool {
        let mut p = libc::pollfd {
            fd: self.read_end.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, no wait.
        let r = unsafe { libc::poll(&mut p, 1, 0) };
        !(r > 0 && p.revents & (libc::POLLHUP | libc::POLLERR) != 0)
    }
}

/// logind's state.
#[derive(Debug, Default)]
pub struct LogindState {
    /// Sessions by id.
    pub sessions: BTreeMap<String, Session>,
    /// seat0's active session.
    pub active: Option<String>,
    /// Inhibitors taken so far.
    pub inhibitors: Vec<Inhibitor>,
}

type Shared<T> = Arc<Mutex<T>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

fn session_path(id: &str) -> OwnedObjectPath {
    ObjectPath::try_from(format!("/org/freedesktop/login1/session/_3{id}"))
        .expect("session path")
        .into()
}

fn user_path(uid: u32) -> OwnedObjectPath {
    ObjectPath::try_from(format!("/org/freedesktop/login1/user/_{uid}"))
        .expect("user path")
        .into()
}

fn slash() -> OwnedObjectPath {
    ObjectPath::try_from("/").expect("/").into()
}

struct Manager {
    s: Shared<LogindState>,
}

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    async fn get_session(&self, id: String) -> fdo::Result<OwnedObjectPath> {
        if lock(&self.s).sessions.contains_key(&id) {
            Ok(session_path(&id))
        } else {
            Err(fdo::Error::Failed(format!("No session '{id}' known")))
        }
    }
    async fn get_seat(&self, id: String) -> fdo::Result<OwnedObjectPath> {
        if id == "seat0" || id == "auto" {
            Ok(ObjectPath::try_from("/org/freedesktop/login1/seat/seat0")
                .expect("seat")
                .into())
        } else {
            Err(fdo::Error::Failed(format!("No seat '{id}' known")))
        }
    }
    async fn get_user(&self, uid: u32) -> fdo::Result<OwnedObjectPath> {
        if lock(&self.s).sessions.values().any(|x| x.uid == uid) {
            Ok(user_path(uid))
        } else {
            Err(fdo::Error::Failed(format!(
                "User ID {uid} is not logged in"
            )))
        }
    }
    async fn list_sessions(&self) -> Vec<(String, u32, String, String, OwnedObjectPath)> {
        lock(&self.s)
            .sessions
            .iter()
            .map(|(id, x)| {
                (
                    id.clone(),
                    x.uid,
                    format!("user{}", x.uid),
                    "seat0".into(),
                    session_path(id),
                )
            })
            .collect()
    }
    async fn inhibit(
        &self,
        what: String,
        who: String,
        why: String,
        mode: String,
    ) -> fdo::Result<zvariant::OwnedFd> {
        let mut fds = [0; 2];
        // SAFETY: pipe2 fills two descriptors we own.
        if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
            return Err(fdo::Error::Failed("pipe".into()));
        }
        // SAFETY: fresh descriptors.
        let (r, w) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
        lock(&self.s).inhibitors.push(Inhibitor {
            what,
            who,
            why,
            mode,
            read_end: r,
        });
        Ok(zvariant::OwnedFd::from(w))
    }
    async fn list_inhibitors(&self) -> Vec<(String, String, String, String, u32, u32)> {
        lock(&self.s)
            .inhibitors
            .iter()
            .filter(|i| i.alive())
            .map(|i| {
                (
                    i.what.clone(),
                    i.who.clone(),
                    i.why.clone(),
                    i.mode.clone(),
                    0,
                    0,
                )
            })
            .collect()
    }
    #[zbus(signal)]
    async fn prepare_for_sleep(e: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
}

struct Seat {
    s: Shared<LogindState>,
}

#[zbus::interface(name = "org.freedesktop.login1.Seat")]
impl Seat {
    #[zbus(property)]
    async fn id(&self) -> String {
        "seat0".into()
    }
    #[zbus(property)]
    async fn active_session(&self) -> (String, OwnedObjectPath) {
        match &lock(&self.s).active {
            Some(id) => (id.clone(), session_path(id)),
            None => (String::new(), slash()),
        }
    }
}

struct SessionObj {
    id: String,
    s: Shared<LogindState>,
}

impl SessionObj {
    fn get(&self) -> fdo::Result<Session> {
        lock(&self.s)
            .sessions
            .get(&self.id)
            .cloned()
            .ok_or_else(|| fdo::Error::UnknownObject(self.id.clone()))
    }
}

#[zbus::interface(name = "org.freedesktop.login1.Session")]
impl SessionObj {
    #[zbus(property)]
    async fn id(&self) -> String {
        self.id.clone()
    }
    #[zbus(property)]
    async fn user(&self) -> fdo::Result<(u32, OwnedObjectPath)> {
        let x = self.get()?;
        Ok((x.uid, user_path(x.uid)))
    }
    #[zbus(property)]
    async fn name(&self) -> fdo::Result<String> {
        Ok(format!("user{}", self.get()?.uid))
    }
    #[zbus(property)]
    async fn remote(&self) -> fdo::Result<bool> {
        Ok(self.get()?.remote)
    }
    #[zbus(property)]
    async fn class(&self) -> fdo::Result<String> {
        Ok(self.get()?.class)
    }
    #[zbus(property)]
    async fn state(&self) -> fdo::Result<String> {
        Ok(self.get()?.state)
    }
    #[zbus(property, name = "Type")]
    async fn kind(&self) -> fdo::Result<String> {
        Ok(self.get()?.kind)
    }
    #[zbus(property)]
    async fn active(&self) -> bool {
        lock(&self.s).active.as_deref() == Some(self.id.as_str())
    }
    #[zbus(property)]
    async fn seat(&self) -> (String, OwnedObjectPath) {
        (
            "seat0".into(),
            ObjectPath::try_from("/org/freedesktop/login1/seat/seat0")
                .expect("seat")
                .into(),
        )
    }
}

struct UserObj {
    uid: u32,
    s: Shared<LogindState>,
}

#[zbus::interface(name = "org.freedesktop.login1.User")]
impl UserObj {
    #[zbus(property, name = "UID")]
    async fn uid(&self) -> u32 {
        self.uid
    }
    #[zbus(property)]
    async fn display(&self) -> (String, OwnedObjectPath) {
        let s = lock(&self.s);
        match s.sessions.iter().find(|(_, x)| x.uid == self.uid) {
            Some((id, _)) => (id.clone(), session_path(id)),
            None => (String::new(), slash()),
        }
    }
}

/// A running fake logind.
#[derive(Clone)]
pub struct Logind {
    conn: Connection,
    /// Its state.
    pub state: Shared<LogindState>,
}

impl Logind {
    /// Lock the state; call [`Logind::sync`] after adding sessions.
    pub fn lock(&self) -> MutexGuard<'_, LogindState> {
        lock(&self.state)
    }

    /// Make `session` the only, active session on seat0 (id `2`, or `c3` for the second).
    pub async fn set_active(&self, id: &str, session: Session) {
        {
            let mut s = self.lock();
            s.sessions.insert(id.into(), session);
            s.active = Some(id.into());
        }
        self.sync().await;
    }

    /// No active session on seat0.
    pub fn clear_active(&self) {
        self.lock().active = None;
    }

    /// Serve objects for all sessions and users.
    pub async fn sync(&self) {
        let (ids, uids): (Vec<String>, Vec<u32>) = {
            let s = self.lock();
            (
                s.sessions.keys().cloned().collect(),
                s.sessions.values().map(|x| x.uid).collect(),
            )
        };
        let srv = self.conn.object_server();
        for id in ids {
            let _ = srv
                .at(
                    session_path(&id),
                    SessionObj {
                        id: id.clone(),
                        s: self.state.clone(),
                    },
                )
                .await;
        }
        for uid in uids {
            let _ = srv
                .at(
                    user_path(uid),
                    UserObj {
                        uid,
                        s: self.state.clone(),
                    },
                )
                .await;
        }
    }

    /// Emit `PrepareForSleep(start)`.
    pub async fn prepare_for_sleep(&self, start: bool) {
        if let Ok(e) = SignalEmitter::new(&self.conn, "/org/freedesktop/login1") {
            let _ = Manager::prepare_for_sleep(&e, start).await;
        }
    }

    /// Inhibitors still held, as `(what, mode)`.
    pub fn live_inhibitors(&self) -> Vec<(String, String)> {
        self.lock()
            .inhibitors
            .iter()
            .filter(|i| i.alive())
            .map(|i| (i.what.clone(), i.mode.clone()))
            .collect()
    }
}

/// Serve a fake logind with one active local session `2` of `uid` on seat0.
pub async fn logind(conn: &Connection, uid: u32) -> zbus::Result<Logind> {
    let state: Shared<LogindState> = Arc::default();
    let srv = conn.object_server();
    srv.at("/org/freedesktop/login1", Manager { s: state.clone() })
        .await?;
    srv.at(
        "/org/freedesktop/login1/seat/seat0",
        Seat { s: state.clone() },
    )
    .await?;
    let l = Logind {
        conn: conn.clone(),
        state,
    };
    l.set_active("2", Session::local(uid)).await;
    conn.request_name("org.freedesktop.login1").await?;
    Ok(l)
}

struct Ppd {
    driver: String,
    profile: Shared<String>,
}

fn entry(pairs: &[(&str, &str)]) -> HashMap<String, OwnedValue> {
    pairs
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                OwnedValue::try_from(Value::from(v.to_string())).expect("value"),
            )
        })
        .collect()
}

#[zbus::interface(name = "org.freedesktop.UPower.PowerProfiles")]
impl Ppd {
    #[zbus(property)]
    async fn active_profile(&self) -> String {
        lock(&self.profile).clone()
    }
    #[zbus(property)]
    async fn set_active_profile(&mut self, p: String) {
        *lock(&self.profile) = p;
    }
    #[zbus(property)]
    async fn profiles(&self) -> Vec<HashMap<String, OwnedValue>> {
        ["power-saver", "balanced", "performance"]
            .iter()
            .map(|p| entry(&[("Profile", p), ("Driver", &self.driver)]))
            .collect()
    }
    #[zbus(property)]
    async fn performance_degraded(&self) -> String {
        String::new()
    }
    #[zbus(property)]
    async fn active_profile_holds(&self) -> Vec<HashMap<String, OwnedValue>> {
        Vec::new()
    }
    #[zbus(property)]
    async fn version(&self) -> String {
        "0.30".into()
    }
}

/// Serve power-profiles-daemon (`tuned` false) or tuned-ppd on a connection of its own.
pub async fn ppd(conn: &Connection, tuned: bool) -> zbus::Result<()> {
    conn.object_server()
        .at(
            "/org/freedesktop/UPower/PowerProfiles",
            Ppd {
                driver: if tuned {
                    "tuned".into()
                } else {
                    "multiple".into()
                },
                profile: Arc::new(Mutex::new("balanced".into())),
            },
        )
        .await?;
    conn.request_name("org.freedesktop.UPower.PowerProfiles")
        .await?;
    if tuned {
        conn.request_name("com.redhat.tuned").await?;
    }
    Ok(())
}

type UnitRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
);

struct Systemd {
    hhd: Shared<bool>,
}

impl Systemd {
    fn rows(&self) -> Vec<UnitRow> {
        let active = *lock(&self.hhd);
        vec![(
            "hhd.service".into(),
            "Handheld Daemon".into(),
            "loaded".into(),
            if active { "active" } else { "inactive" }.into(),
            if active { "running" } else { "dead" }.into(),
            String::new(),
            ObjectPath::try_from("/org/freedesktop/systemd1/unit/hhd_2eservice")
                .expect("unit")
                .into(),
            0,
            String::new(),
            slash(),
        )]
    }
}

fn glob(pattern: &str, s: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == s,
        Some((a, b)) => s.len() >= a.len() + b.len() && s.starts_with(a) && s.ends_with(b),
    }
}

#[zbus::interface(name = "org.freedesktop.systemd1.Manager")]
impl Systemd {
    async fn list_units(&self) -> Vec<UnitRow> {
        self.rows()
    }
    async fn list_units_by_patterns(
        &self,
        states: Vec<String>,
        patterns: Vec<String>,
    ) -> Vec<UnitRow> {
        self.rows()
            .into_iter()
            .filter(|r| states.is_empty() || states.contains(&r.3) || states.contains(&r.4))
            .filter(|r| patterns.is_empty() || patterns.iter().any(|p| glob(p, &r.0)))
            .collect()
    }
}

/// Serve a systemd manager whose only unit is `hhd.service`; returns its "active" switch.
pub async fn systemd(conn: &Connection) -> zbus::Result<Shared<bool>> {
    let hhd = Arc::new(Mutex::new(false));
    conn.object_server()
        .at("/org/freedesktop/systemd1", Systemd { hhd: hhd.clone() })
        .await?;
    conn.request_name("org.freedesktop.systemd1").await?;
    Ok(hhd)
}
