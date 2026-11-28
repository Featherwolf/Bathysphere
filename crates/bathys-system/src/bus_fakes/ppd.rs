// SPDX-License-Identifier: GPL-2.0-or-later
//! A fake power-profiles-daemon (or tuned-ppd) on D-Bus with the daemon's hold rules
//! (`src/power-profiles-daemon.c` `hold_profile`, `release_profile`, `holder_disappeared`,
//! `effective_hold_profile`): only `performance` and `power-saver` can be held, a hold belongs
//! to the caller's unique name and ends when that name vanishes, `power-saver` wins, a user
//! choice (`ActiveProfile` set) drops every hold.

// zbus generates undocumented signal helpers for the (private) interface structs.
#![allow(missing_docs)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use zbus::message::Header;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{fdo, Connection};

use crate::power_profiles::{BUS_NAME, PATH};

/// One hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hold {
    /// Cookie.
    pub cookie: u32,
    /// `performance` or `power-saver`.
    pub profile: String,
    /// Reason.
    pub reason: String,
    /// Application id.
    pub application_id: String,
    /// The holder's unique name.
    pub requester: String,
}

/// Shared state of the fake daemon.
#[derive(Debug)]
pub struct PpdState {
    /// `Profiles` names.
    pub profiles: Vec<String>,
    /// `Driver` of every profile (`tuned` makes it tuned-ppd).
    pub driver: String,
    /// The user's last choice.
    pub selected: String,
    /// Holds in creation order.
    pub holds: Vec<Hold>,
    /// `PerformanceDegraded`.
    pub degraded: String,
    /// Refuse `HoldProfile` with `AccessDenied` (polkit says no).
    pub deny_holds: bool,
    next_cookie: u32,
}

impl PpdState {
    fn effective(&self) -> String {
        if self.holds.iter().any(|h| h.profile == "power-saver") {
            "power-saver".into()
        } else if let Some(h) = self.holds.last() {
            h.profile.clone()
        } else {
            self.selected.clone()
        }
    }
}

/// Handle to a running fake; clones share state.
#[derive(Debug, Clone)]
pub struct FakePpd {
    state: Arc<Mutex<PpdState>>,
}

impl FakePpd {
    /// Lock the state.
    pub fn lock(&self) -> MutexGuard<'_, PpdState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The profile the daemon applies now.
    pub fn active(&self) -> String {
        self.lock().effective()
    }
}

struct Iface {
    state: Arc<Mutex<PpdState>>,
}

impl Iface {
    fn lock(&self) -> MutexGuard<'_, PpdState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }
}

fn dict(pairs: &[(&str, &str)]) -> HashMap<String, OwnedValue> {
    pairs
        .iter()
        .map(|(k, v)| {
            (
                k.to_string(),
                OwnedValue::try_from(Value::from(v.to_string())).expect("string value"),
            )
        })
        .collect()
}

#[zbus::interface(name = "org.freedesktop.UPower.PowerProfiles")]
impl Iface {
    async fn hold_profile(
        &self,
        profile: String,
        reason: String,
        application_id: String,
        #[zbus(header)] hdr: Header<'_>,
    ) -> fdo::Result<u32> {
        let mut s = self.lock();
        if profile != "performance" && profile != "power-saver" {
            return Err(fdo::Error::InvalidArgs(
                "Only profiles 'performance' and 'power-saver' can be a hold profile".into(),
            ));
        }
        if !s.profiles.contains(&profile) {
            return Err(fdo::Error::InvalidArgs(format!(
                "Cannot hold profile '{profile}' as it is not available"
            )));
        }
        if s.deny_holds {
            return Err(fdo::Error::AccessDenied("Not Authorized".into()));
        }
        let cookie = s.next_cookie;
        s.next_cookie += 1;
        s.holds.push(Hold {
            cookie,
            profile,
            reason,
            application_id,
            requester: hdr.sender().map(|n| n.to_string()).unwrap_or_default(),
        });
        Ok(cookie)
    }

    async fn release_profile(
        &self,
        cookie: u32,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        {
            let mut s = self.lock();
            let Some(i) = s.holds.iter().position(|h| h.cookie == cookie) else {
                return Err(fdo::Error::InvalidArgs(format!(
                    "No hold with cookie  {cookie}"
                )));
            };
            s.holds.remove(i);
        }
        let _ = Self::profile_released(&emitter, cookie).await;
        Ok(())
    }

    /// `ProfileReleased(cookie)`.
    #[zbus(signal)]
    async fn profile_released(emitter: &SignalEmitter<'_>, cookie: u32) -> zbus::Result<()>;

    #[zbus(property)]
    async fn active_profile(&self) -> String {
        self.lock().effective()
    }

    #[zbus(property)]
    async fn set_active_profile(&mut self, profile: String) -> fdo::Result<()> {
        let mut s = self.lock();
        if !s.profiles.contains(&profile) {
            return Err(fdo::Error::InvalidArgs(format!(
                "Invalid profile name '{profile}'"
            )));
        }
        s.selected = profile;
        s.holds.clear();
        Ok(())
    }

    #[zbus(property)]
    async fn profiles(&self) -> Vec<HashMap<String, OwnedValue>> {
        let s = self.lock();
        s.profiles
            .iter()
            .map(|p| dict(&[("Profile", p), ("Driver", &s.driver)]))
            .collect()
    }

    #[zbus(property)]
    async fn performance_degraded(&self) -> String {
        self.lock().degraded.clone()
    }

    #[zbus(property)]
    async fn performance_inhibited(&self) -> String {
        String::new()
    }

    #[zbus(property)]
    async fn active_profile_holds(&self) -> Vec<HashMap<String, OwnedValue>> {
        self.lock()
            .holds
            .iter()
            .map(|h| {
                dict(&[
                    ("ApplicationId", &h.application_id),
                    ("Profile", &h.profile),
                    ("Reason", &h.reason),
                ])
            })
            .collect()
    }

    #[zbus(property)]
    async fn version(&self) -> String {
        "0.30".into()
    }
}

/// Serve a fake daemon on `conn`'s bus (claims `org.freedesktop.UPower.PowerProfiles`).
/// `driver` `tuned` makes it look like tuned-ppd.
pub async fn serve(conn: &Connection, driver: &str) -> zbus::Result<FakePpd> {
    let state = Arc::new(Mutex::new(PpdState {
        profiles: ["power-saver", "balanced", "performance"]
            .map(String::from)
            .to_vec(),
        driver: driver.to_string(),
        selected: "balanced".into(),
        holds: Vec::new(),
        degraded: String::new(),
        deny_holds: false,
        next_cookie: 1,
    }));
    conn.object_server()
        .at(
            PATH,
            Iface {
                state: state.clone(),
            },
        )
        .await?;
    conn.request_name(BUS_NAME).await?;
    let s2 = state.clone();
    super::on_name_lost(conn, move |name| {
        let mut s = s2.lock().unwrap_or_else(|p| p.into_inner());
        s.holds.retain(|h| h.requester != name);
    });
    Ok(FakePpd { state })
}
