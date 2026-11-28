// SPDX-License-Identifier: GPL-2.0-or-later
//! A fake systemd-logind with the read-only objects [`crate::logind`] uses: seat0's
//! `ActiveSession`, sessions, users' `Display`, `Manager.GetUser` and the `PrepareForSleep`
//! signal.

// zbus generates undocumented signal helpers for the (private) interface structs.
#![allow(missing_docs)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};

use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedObjectPath};
use zbus::{fdo, Connection};

use crate::logind::{BUS_NAME, MANAGER_PATH, SEAT0_PATH};

/// One fake session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FakeSession {
    /// Id (also the object path's last element).
    pub id: String,
    /// uid.
    pub uid: u32,
    /// User name.
    pub name: String,
    /// `Remote`.
    pub remote: bool,
    /// `Class`.
    pub class: String,
    /// `State`.
    pub state: String,
    /// `Type`.
    pub session_type: String,
}

impl FakeSession {
    /// An active local graphical user session.
    pub fn user(id: &str, uid: u32) -> Self {
        FakeSession {
            id: id.into(),
            uid,
            name: format!("user{uid}"),
            remote: false,
            class: "user".into(),
            state: "active".into(),
            session_type: "wayland".into(),
        }
    }
}

/// Shared state: sessions by id, seat0's active session, each user's display session.
#[derive(Debug, Default)]
pub struct LogindState {
    /// Sessions by id.
    pub sessions: BTreeMap<String, FakeSession>,
    /// seat0's active session id.
    pub active: Option<String>,
    /// uid → display session id.
    pub display: BTreeMap<u32, String>,
}

fn session_path(id: &str) -> OwnedObjectPath {
    let escaped: String = id
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("_{b:02x}")
            }
        })
        .collect();
    ObjectPath::try_from(format!("/org/freedesktop/login1/session/_{escaped}"))
        .expect("session path")
        .into()
}

fn user_path(uid: u32) -> OwnedObjectPath {
    ObjectPath::try_from(format!("/org/freedesktop/login1/user/_{uid}"))
        .expect("user path")
        .into()
}

fn root() -> OwnedObjectPath {
    ObjectPath::try_from("/").expect("root").into()
}

type Shared = Arc<Mutex<LogindState>>;

fn lock(s: &Shared) -> MutexGuard<'_, LogindState> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

struct Manager {
    state: Shared,
}

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl Manager {
    async fn get_user(&self, uid: u32) -> fdo::Result<OwnedObjectPath> {
        let s = lock(&self.state);
        if s.sessions.values().any(|x| x.uid == uid) {
            Ok(user_path(uid))
        } else {
            Err(fdo::Error::Failed(format!(
                "NoSuchUser: User ID {uid} is not logged in"
            )))
        }
    }

    async fn get_session(&self, id: String) -> fdo::Result<OwnedObjectPath> {
        let s = lock(&self.state);
        if s.sessions.contains_key(&id) {
            Ok(session_path(&id))
        } else {
            Err(fdo::Error::Failed(format!(
                "NoSuchSession: No session '{id}' known"
            )))
        }
    }

    /// `PrepareForSleep(start)`.
    #[zbus(signal)]
    async fn prepare_for_sleep(emitter: &SignalEmitter<'_>, start: bool) -> zbus::Result<()>;
}

struct Seat {
    state: Shared,
}

#[zbus::interface(name = "org.freedesktop.login1.Seat")]
impl Seat {
    #[zbus(property)]
    async fn active_session(&self) -> (String, OwnedObjectPath) {
        match &lock(&self.state).active {
            Some(id) => (id.clone(), session_path(id)),
            None => (String::new(), root()),
        }
    }
}

struct Session {
    id: String,
    state: Shared,
}

impl Session {
    fn get(&self) -> fdo::Result<FakeSession> {
        lock(&self.state)
            .sessions
            .get(&self.id)
            .cloned()
            .ok_or_else(|| fdo::Error::UnknownObject(self.id.clone()))
    }
}

#[zbus::interface(name = "org.freedesktop.login1.Session")]
impl Session {
    #[zbus(property)]
    async fn id(&self) -> fdo::Result<String> {
        Ok(self.get()?.id)
    }
    #[zbus(property)]
    async fn user(&self) -> fdo::Result<(u32, OwnedObjectPath)> {
        let s = self.get()?;
        Ok((s.uid, user_path(s.uid)))
    }
    #[zbus(property)]
    async fn name(&self) -> fdo::Result<String> {
        Ok(self.get()?.name)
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
    async fn session_type(&self) -> fdo::Result<String> {
        Ok(self.get()?.session_type)
    }
    #[zbus(property)]
    async fn active(&self) -> fdo::Result<bool> {
        let s = self.get()?;
        Ok(lock(&self.state).active.as_deref() == Some(s.id.as_str()))
    }
}

struct User {
    uid: u32,
    state: Shared,
}

#[zbus::interface(name = "org.freedesktop.login1.User")]
impl User {
    #[zbus(property, name = "UID")]
    async fn uid(&self) -> u32 {
        self.uid
    }
    #[zbus(property)]
    async fn display(&self) -> (String, OwnedObjectPath) {
        match lock(&self.state).display.get(&self.uid) {
            Some(id) => (id.clone(), session_path(id)),
            None => (String::new(), root()),
        }
    }
}

/// Handle to a running fake logind.
#[derive(Debug, Clone)]
pub struct FakeLogind {
    conn: Connection,
    state: Shared,
}

impl FakeLogind {
    /// Lock the state (change sessions; call [`FakeLogind::sync`] after adding one).
    pub fn lock(&self) -> MutexGuard<'_, LogindState> {
        lock(&self.state)
    }

    /// Serve objects for sessions and users added since the last call.
    pub async fn sync(&self) -> zbus::Result<()> {
        let (sessions, uids): (Vec<String>, Vec<u32>) = {
            let s = self.lock();
            (
                s.sessions.keys().cloned().collect(),
                s.sessions.values().map(|x| x.uid).collect(),
            )
        };
        let server = self.conn.object_server();
        for id in sessions {
            let _ = server
                .at(
                    session_path(&id),
                    Session {
                        id: id.clone(),
                        state: self.state.clone(),
                    },
                )
                .await?;
        }
        for uid in uids {
            let _ = server
                .at(
                    user_path(uid),
                    User {
                        uid,
                        state: self.state.clone(),
                    },
                )
                .await?;
        }
        Ok(())
    }

    /// Emit `PrepareForSleep(start)`.
    pub async fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()> {
        let emitter = SignalEmitter::new(&self.conn, MANAGER_PATH)?;
        Manager::prepare_for_sleep(&emitter, start).await
    }
}

/// Serve a fake logind on `conn`'s bus with one active local user session `"2"` of `uid`
/// on seat0, which is also that user's display session.
pub async fn serve(conn: &Connection, uid: u32) -> zbus::Result<FakeLogind> {
    let state: Shared = Arc::default();
    {
        let mut s = lock(&state);
        s.sessions.insert("2".into(), FakeSession::user("2", uid));
        s.active = Some("2".into());
        s.display.insert(uid, "2".into());
    }
    conn.object_server()
        .at(
            MANAGER_PATH,
            Manager {
                state: state.clone(),
            },
        )
        .await?;
    conn.object_server()
        .at(
            SEAT0_PATH,
            Seat {
                state: state.clone(),
            },
        )
        .await?;
    let fake = FakeLogind {
        conn: conn.clone(),
        state,
    };
    fake.sync().await?;
    conn.request_name(BUS_NAME).await?;
    Ok(fake)
}
