// SPDX-License-Identifier: GPL-2.0-or-later
//! The hardware part of hostd's `health` (SPEC §8.2 `health` `hardware`, §4 Health), from
//! the backends of §11.2: steamos-manager, power-profiles-daemon, the Hw1 provider and
//! logind. hostd adds the per-knob `knobs` list (backend, owner, lease, co-writers,
//! override state, last read-back), which depends on its own lease table.
//!
//! Everything here is a read: introspection, properties, `NameHasOwner` and `/proc/*/comm`.

use std::path::Path;

use serde::{Deserialize, Serialize};
use zbus::names::BusName;
use zbus::Connection;

use crate::hw1::{Hw1Control, ProviderState};
use crate::logind::{Logind, LogindStatus};
use crate::power_profiles::{EnergyControl, EnergyDaemon};
use crate::steamos_manager::{Backend, HardwareControl, HwInterface, POWERSTATION_BUS_NAME};

/// One steamos-manager hardware interface.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthInterface {
    /// Short name, e.g. `TdpLimit1`.
    pub name: String,
    /// `local` or `remote`.
    pub backend: String,
    /// The remote's bus name, when relayed and known.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
}

/// The Hw1 provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderHealth {
    /// The main bus name's owner (unique name).
    pub bus_name: String,
    /// `ProviderName`.
    pub name: String,
    /// `ProviderVersion`.
    pub version: String,
    /// `ApiVersion`.
    pub api: u32,
    /// `DeviceId`.
    pub device: String,
    /// SPEC §5.3 provider state.
    pub state: ProviderState,
    /// `ok`, `partial` or `missing` (knobs unavailable for reason `grants`).
    pub grants: String,
}

/// A daemon that also writes hardware.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonHealth {
    /// `powerstation` or `hhd`.
    pub name: String,
    /// Running now.
    pub present: bool,
    /// Whether it authenticates callers (both accept unauthenticated writes).
    pub authenticated: bool,
}

/// `health.hardware` without hostd's `knobs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareHealth {
    /// `present` or `absent`.
    pub steamos_manager: String,
    /// steamos-manager's hardware interfaces present now.
    pub interfaces: Vec<HealthInterface>,
    /// `present` or `absent` (hostd reports `unauthorized` after a refused hold).
    pub ppd: String,
    /// Which energy daemon answers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ppd_daemon: Option<EnergyDaemon>,
    /// The Hw1 provider, when one owns the name.
    pub provider: Option<ProviderHealth>,
    /// Other hardware daemons.
    pub daemons: Vec<DaemonHealth>,
    /// The seat0 session check (whether a provider would accept hostd's uid).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<LogindStatus>,
    /// Human-readable problems (bounds wider than hostd's table, schema mismatches,
    /// unrecognised identity, logind errors).
    pub warnings: Vec<String>,
}

/// Inputs of [`hardware_health`].
pub struct HealthSources<'a> {
    /// steamos-manager (session bus).
    pub steamos_manager: &'a dyn HardwareControl,
    /// power-profiles-daemon / tuned-ppd.
    pub energy: &'a dyn EnergyControl,
    /// The Hw1 provider.
    pub hw1: &'a dyn Hw1Control,
    /// logind, when the system bus is reachable.
    pub logind: Option<&'a Logind>,
    /// The system bus, for `NameHasOwner` of other daemons.
    pub system: Option<&'a Connection>,
    /// The uid hostd runs as.
    pub uid: u32,
    /// `/proc` (a fixture tree in tests).
    pub proc_root: &'a Path,
    /// hostd's revocation predicate `(ProviderName, ProviderVersion) -> revoked`.
    pub is_revoked: &'a (dyn Fn(&str, &str) -> bool + Send + Sync),
}

/// Whether a process named `comm` runs (`/proc/<pid>/comm`).
pub fn process_running(proc_root: &Path, comm: &str) -> bool {
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return false;
    };
    entries.filter_map(|e| e.ok()).any(|e| {
        e.file_name()
            .to_string_lossy()
            .bytes()
            .all(|b| b.is_ascii_digit())
            && crate::fs_util::read_text(&e.path().join("comm"), 256)
                .is_ok_and(|c| c.trim_end() == comm)
    })
}

async fn name_has_owner(conn: &Connection, name: &str) -> bool {
    let Ok(dbus) = zbus::fdo::DBusProxy::new(conn).await else {
        return false;
    };
    let Ok(name) = BusName::try_from(name) else {
        return false;
    };
    dbus.name_has_owner(name).await.unwrap_or(false)
}

/// Collect `health.hardware` (module docs). Failures of one source become warnings.
pub async fn hardware_health(src: HealthSources<'_>) -> HardwareHealth {
    let mut warnings = Vec::new();
    let som = match src.steamos_manager.probe().await {
        Ok(p) => Some(p),
        Err(e) => {
            warnings.push(format!("steamos-manager: {e}"));
            None
        }
    };
    let mut interfaces = Vec::new();
    if let Some(p) = &som {
        for iface in HwInterface::ALL {
            let Some(b) = p.backend(iface) else { continue };
            interfaces.push(HealthInterface {
                name: iface.short_name().to_string(),
                backend: if b == Backend::SteamOsManagerRemote {
                    "remote".into()
                } else {
                    "local".into()
                },
                owner: p.remote(iface).and_then(|r| r.bus_name.clone()),
            });
        }
    }
    let energy = match src.energy.probe().await {
        Ok(p) => p,
        Err(e) => {
            warnings.push(format!("power-profiles-daemon: {e}"));
            Default::default()
        }
    };
    let provider = match src.hw1.probe().await {
        Ok(p) if p.present => {
            warnings.extend(p.problems.iter().map(|w| format!("Hw1 provider: {w}")));
            warnings.extend(p.bounds_warnings.iter().cloned());
            let grants_missing = p.unavailable.values().filter(|r| *r == "grants").count();
            let grants = if grants_missing == 0 {
                "ok"
            } else if grants_missing >= p.knobs.len() + grants_missing {
                "missing"
            } else {
                "partial"
            };
            p.state(src.is_revoked).map(|state| ProviderHealth {
                bus_name: p.unique_name.clone().unwrap_or_default(),
                name: p.provider_name.clone().unwrap_or_default(),
                version: p.provider_version.clone().unwrap_or_default(),
                api: p.api_version.unwrap_or(0),
                device: p.device_id.clone().unwrap_or_default(),
                state,
                grants: grants.into(),
            })
        }
        Ok(_) => None,
        Err(e) => {
            warnings.push(format!("Hw1 provider: {e}"));
            None
        }
    };
    let powerstation = match src.system {
        Some(c) => name_has_owner(c, POWERSTATION_BUS_NAME).await,
        None => som
            .as_ref()
            .and_then(|p| p.powerstation_on_system_bus)
            .unwrap_or(false),
    };
    let daemons = vec![
        DaemonHealth {
            name: "powerstation".into(),
            present: powerstation,
            authenticated: false,
        },
        DaemonHealth {
            name: "hhd".into(),
            present: process_running(src.proc_root, "hhd"),
            authenticated: false,
        },
    ];
    let session = match src.logind {
        Some(l) => match l.status(src.uid).await {
            Ok(s) => {
                if s.present && !s.provider_would_authorize {
                    warnings.push(
                        "seat0's active session is not this user's active local session: a Hw1 provider will refuse hostd"
                            .into(),
                    );
                }
                Some(s)
            }
            Err(e) => {
                warnings.push(format!("logind: {e}"));
                None
            }
        },
        None => None,
    };
    HardwareHealth {
        steamos_manager: if som.as_ref().is_some_and(|p| p.service_present) {
            "present".into()
        } else {
            "absent".into()
        },
        interfaces,
        ppd: if energy.present { "present" } else { "absent" }.into(),
        ppd_daemon: energy.daemon,
        provider,
        daemons,
        session,
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn process_scan() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("123")).unwrap();
        std::fs::write(dir.path().join("123/comm"), "hhd\n").unwrap();
        std::fs::create_dir_all(dir.path().join("self")).unwrap();
        std::fs::write(dir.path().join("self/comm"), "hhd\n").unwrap();
        assert!(process_running(dir.path(), "hhd"));
        assert!(!process_running(dir.path(), "PowerStation"));
        assert!(!process_running(&dir.path().join("missing"), "hhd"));
    }
}
