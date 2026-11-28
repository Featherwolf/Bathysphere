// SPDX-License-Identifier: GPL-2.0-or-later
//! The knob registry (§11.2): which backend serves each knob now, in the order steamos-manager
//! local, steamos-manager relayed remote, power-profiles-daemon or tuned-ppd, Hw1; and the bounds
//! hostd adds to a backend's own (§11.3: hostd's DMI table and the hard limits, intersected,
//! never clamped).
//!
//! A [`Snapshot`] probes every backend once (introspection; nothing is cached between calls) and
//! answers [`Snapshot::resolve`] for any knob. A knob steamos-manager serves (locally or through a
//! remote) is never routed to the provider; a Hw1 knob is used only from a recognised provider
//! (known `ApiVersion`, a `DeviceId` in hostd's table, not revoked) that lists it in `Knobs`;
//! `epp` only while nothing owns `org.freedesktop.UPower.PowerProfiles` and tuned does not run.

use std::path::Path;

use bathys_proto::hardware::Knob;
use bathys_system::hw1::{Hw1Probe, ProviderState};
use bathys_system::hw_bounds::{self, hard, DeviceBounds};
use bathys_system::power_profiles::{EnergyDaemon, EnergyProbe};
use bathys_system::steamos_manager::{Backend, HardwareProbe, HwInterface};

use super::backends::{Backends, Revocations};
use super::sysfs;
use crate::types::{rpc_err, ErrorCode, RpcError, RpcResult};

/// Where a knob's calls go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// steamos-manager's interface (local or relayed).
    Som(HwInterface),
    /// power-profiles-daemon or tuned-ppd holds.
    Energy(EnergyDaemon),
    /// The Hw1 provider.
    Hw1,
}

/// One knob's resolution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    /// The route, or `None` when no backend serves it now.
    pub route: Option<Route>,
    /// The §5.3 backend id (`none` when absent).
    pub backend: String,
    /// Why it is unavailable.
    pub reason: Option<String>,
}

impl Resolved {
    fn none(reason: impl Into<String>) -> Resolved {
        Resolved { route: None, backend: "none".into(), reason: Some(reason.into()) }
    }

    /// The route, or `ENOTSUP` with the reason.
    pub fn require(&self, knob: Knob) -> RpcResult<Route> {
        self.route.clone().ok_or_else(|| {
            rpc_err(
                ErrorCode::Enotsup,
                format!("`{knob}` is not available on this device: {}", self.reason.as_deref().unwrap_or("no backend")),
            )
        })
    }
}

/// The steamos-manager interface of a knob, if it has one.
pub fn som_interface(knob: Knob) -> Option<HwInterface> {
    Some(match knob {
        Knob::Tdp => HwInterface::TdpLimit1,
        Knob::Gpu => HwInterface::GpuPerformanceLevel1,
        Knob::GpuPowerProfile => HwInterface::GpuPowerProfile1,
        Knob::Profile => HwInterface::PerformanceProfile1,
        Knob::CpuBoost => HwInterface::CpuBoost1,
        Knob::ChargeLimit => HwInterface::BatteryChargeLimit1,
        Knob::Governor => HwInterface::CpuScaling1,
        Knob::Fan => HwInterface::FanControl1,
        _ => return None,
    })
}

/// The knobs a steamos-manager interface serves.
pub fn knob_of_interface(iface: HwInterface) -> Knob {
    match iface {
        HwInterface::TdpLimit1 => Knob::Tdp,
        HwInterface::GpuPerformanceLevel1 => Knob::Gpu,
        HwInterface::GpuPowerProfile1 => Knob::GpuPowerProfile,
        HwInterface::PerformanceProfile1 => Knob::Profile,
        HwInterface::CpuBoost1 => Knob::CpuBoost,
        HwInterface::CpuScaling1 => Knob::Governor,
        HwInterface::FanControl1 => Knob::Fan,
        HwInterface::BatteryChargeLimit1 => Knob::ChargeLimit,
    }
}

/// Is this knob one a Hw1 provider may serve directly (not through a remote)?
pub fn is_hw1_knob(knob: Knob) -> bool {
    matches!(
        knob,
        Knob::Boost
            | Knob::Epp
            | Knob::CpuLimits
            | Knob::SocBalance
            | Knob::GpuRange
            | Knob::Fan
            | Knob::ChargeBehaviour
            | Knob::PackagePower
    )
}

/// Every backend probed once.
#[derive(Debug, Clone)]
pub struct Snapshot {
    /// steamos-manager (`None`: the probe failed).
    pub som: Option<HardwareProbe>,
    /// Why the steamos-manager probe failed.
    pub som_error: Option<String>,
    /// power-profiles-daemon / tuned-ppd.
    pub energy: EnergyProbe,
    /// The Hw1 provider.
    pub hw1: Hw1Probe,
    /// Its §5.3 state (`None`: not installed).
    pub hw1_state: Option<ProviderState>,
    /// tuned runs (EPP is left to it).
    pub tuned: bool,
}

impl Snapshot {
    /// Probe every backend now.
    pub async fn take(be: &Backends, revocations: &Revocations, root: &Path) -> Snapshot {
        let (som, energy, hw1) = tokio::join!(be.som.probe(), be.energy.probe(), be.hw1.probe());
        let (som, som_error) = match som {
            Ok(p) => (Some(p), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let hw1 = hw1.unwrap_or_default();
        let hw1_state = hw1.state(|n, v| revocations.is_revoked(n, v));
        let root = root.to_path_buf();
        let tuned = tokio::task::spawn_blocking(move || sysfs::process_names(&root).iter().any(|p| p == "tuned"))
            .await
            .unwrap_or(false);
        Snapshot { som, som_error, energy: energy.unwrap_or_default(), hw1, hw1_state, tuned }
    }

    /// The §5.3 backend id of a steamos-manager interface (`steamos-manager`, or
    /// `steamos-manager-remote:<bus name>`; the in-memory fake counts as local).
    fn som_backend(&self, iface: HwInterface) -> Option<String> {
        let p = self.som.as_ref()?;
        Some(match p.backend(iface)? {
            Backend::SteamOsManager | Backend::Fake => "steamos-manager".to_owned(),
            Backend::SteamOsManagerRemote => match p.remote(iface).and_then(|r| r.bus_name.clone()) {
                Some(b) if bathys_proto::hardware::is_bus_name(&b) => format!("steamos-manager-remote:{b}"),
                _ => "steamos-manager-remote:unknown.remote".to_owned(),
            },
        })
    }

    /// Is the provider usable at all? `Err` carries the reason.
    pub fn provider_usable(&self) -> Result<(), String> {
        match self.hw1_state {
            None => Err("provider not installed".into()),
            Some(ProviderState::Ok | ProviderState::GrantsMissing) => Ok(()),
            Some(ProviderState::Unrecognised) => Err("unrecognised provider".into()),
            Some(ProviderState::Revoked) => Err("revoked provider".into()),
            Some(ProviderState::Disabled) => Err("provider disabled".into()),
        }
    }

    fn hw1_resolve(&self, knob: Knob) -> Resolved {
        if let Err(r) = self.provider_usable() {
            return Resolved::none(r);
        }
        if knob == Knob::Epp {
            if self.energy.present {
                let who = self.energy.daemon.map(EnergyDaemon::cowriter_name).unwrap_or("power-profiles-daemon");
                return Resolved::none(format!("{who} owns EPP"));
            }
            if self.tuned {
                return Resolved::none("tuned owns EPP");
            }
        }
        if !self.hw1.knobs.iter().any(|k| k == knob.as_str()) {
            let why = self.hw1.unavailable.get(knob.as_str()).cloned().unwrap_or_else(|| "not offered".into());
            return Resolved::none(format!("provider: {}", reason_words(&why)));
        }
        Resolved { route: Some(Route::Hw1), backend: "provider".into(), reason: None }
    }

    /// Which backend serves `knob` now.
    pub fn resolve(&self, knob: Knob) -> Resolved {
        if let Some(iface) = som_interface(knob) {
            if let Some(backend) = self.som_backend(iface) {
                return Resolved { route: Some(Route::Som(iface)), backend, reason: None };
            }
            if knob != Knob::Fan {
                return Resolved::none(match &self.som {
                    Some(p) if p.service_present => format!("steamos-manager does not offer {}", iface.short_name()),
                    _ => "steamos-manager is not running".to_owned(),
                });
            }
        }
        if knob == Knob::Energy {
            return if self.energy.present {
                let d = self.energy.daemon.unwrap_or(EnergyDaemon::PowerProfilesDaemon);
                Resolved { route: Some(Route::Energy(d)), backend: d.backend_id().into(), reason: None }
            } else {
                Resolved::none("power-profiles-daemon is not running")
            };
        }
        if is_hw1_knob(knob) {
            return self.hw1_resolve(knob);
        }
        Resolved::none("no backend")
    }

    /// hostd's device entry: the provider's `DeviceId` when it is recognised, else the DMI match.
    pub fn table(&self, root: &Path) -> Option<&'static DeviceBounds> {
        if self.provider_usable().is_ok() {
            if let Some(t) = self.hw1.device_id.as_deref().and_then(hw_bounds::by_id) {
                return Some(t);
            }
        }
        let (v, p) = sysfs::dmi(root);
        hw_bounds::for_dmi(&v, &p)
    }
}

/// A provider `Describe` reason in plain words.
pub fn reason_words(r: &str) -> String {
    match r {
        "kernel" => "the kernel does not offer it".into(),
        "grants" => "its sysfs grants are missing".into(),
        "locked" => "the firmware locked it".into(),
        "device" => "not on this device".into(),
        "disabled" => "provider disabled".into(),
        "" => "not offered".into(),
        other => match other.strip_prefix("busy:") {
            Some(who) => format!("{who} also writes it"),
            None => other.to_owned(),
        },
    }
}

/// `EINVAL` (never clamped, §11.3).
pub fn out_of_range(
    what: &str,
    v: impl std::fmt::Display,
    lo: impl std::fmt::Display,
    hi: impl std::fmt::Display,
) -> RpcError {
    rpc_err(ErrorCode::Einval, format!("{what} {v} is outside [{lo}, {hi}]; nothing was written"))
}

/// The TDP range hostd accepts: the backend's ∩ the RAPL hard limits ∩ the device entry's
/// sustained range up to its admin cap. `ENOTSUP` when they do not overlap.
pub fn tdp_bounds(min: u32, max: u32, table: Option<&DeviceBounds>) -> RpcResult<(u32, u32)> {
    let mut lo = min.max(hard::RAPL_MW.start().div_ceil(1000));
    let mut hi = max.min(hard::RAPL_MW.end() / 1000);
    if let Some(r) = table.and_then(|t| t.knob_range("tdp")) {
        lo = lo.max(*r.start());
        hi = hi.min(*r.end());
    }
    if lo > hi {
        return Err(rpc_err(ErrorCode::Enotsup, "the TDP range does not overlap hostd's device table"));
    }
    Ok((lo, hi))
}

/// The charge-limit range hostd accepts: the backend's ∩ 20–100 % ∩ the device entry.
pub fn charge_bounds(min: u8, max: u8, table: Option<&DeviceBounds>) -> RpcResult<(u8, u8)> {
    let mut lo = u32::from(min).max(*hard::CHARGE_PERCENT.start());
    let mut hi = u32::from(max).min(*hard::CHARGE_PERCENT.end());
    if let Some(r) = table.and_then(|t| t.knob_range("chargeLimit")) {
        lo = lo.max(*r.start());
        hi = hi.min(*r.end());
    }
    if lo > hi {
        return Err(rpc_err(ErrorCode::Enotsup, "the charge-limit range does not overlap hostd's device table"));
    }
    Ok((lo as u8, hi as u8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use bathys_system::steamos_manager::RemoteInfo;

    fn snapshot() -> Snapshot {
        Snapshot {
            som: Some(HardwareProbe {
                service_present: true,
                tdp: Some(Backend::SteamOsManagerRemote),
                fan: None,
                governor: Some(Backend::SteamOsManager),
                remotes: vec![RemoteInfo {
                    interface: HwInterface::TdpLimit1.dbus_name().into(),
                    bus_name: Some("io.github.featherwolf.Bathysphere.Hw1.TdpLimit1".into()),
                    has_owner: Some(true),
                    cooperative: true,
                }],
                ..Default::default()
            }),
            som_error: None,
            energy: EnergyProbe {
                present: true,
                daemon: Some(EnergyDaemon::TunedPpd),
                version: None,
                profiles: vec![],
            },
            hw1: Hw1Probe {
                present: true,
                knobs: vec!["fan".into(), "boost".into(), "epp".into()],
                unavailable: [("socBalance".to_owned(), "grants".to_owned())].into(),
                device_id: Some("onexplayer-3".into()),
                ..Default::default()
            },
            hw1_state: Some(ProviderState::GrantsMissing),
            tuned: false,
        }
    }

    #[test]
    fn backend_order_and_reasons() {
        let s = snapshot();
        let r = s.resolve(Knob::Tdp);
        assert_eq!(r.backend, "steamos-manager-remote:io.github.featherwolf.Bathysphere.Hw1.TdpLimit1");
        assert_eq!(s.resolve(Knob::Governor).backend, "steamos-manager");
        assert_eq!(s.resolve(Knob::Fan).route, Some(Route::Hw1), "no FanControl1: the provider's FanMode1");
        assert_eq!(s.resolve(Knob::Energy).backend, "tuned-ppd");
        assert_eq!(s.resolve(Knob::Epp).reason.as_deref(), Some("tuned-ppd owns EPP"));
        assert_eq!(s.resolve(Knob::SocBalance).reason.as_deref(), Some("provider: its sysfs grants are missing"));
        assert_eq!(
            s.resolve(Knob::Profile).reason.as_deref(),
            Some("steamos-manager does not offer PerformanceProfile1")
        );
        assert!(s.resolve(Knob::CpuBoost).require(Knob::CpuBoost).unwrap_err().message.contains("CpuBoost1"));
        let mut s2 = s.clone();
        s2.som.as_mut().unwrap().fan = Some(Backend::SteamOsManager);
        assert_eq!(s2.resolve(Knob::Fan).route, Some(Route::Som(HwInterface::FanControl1)), "steamos-manager first");
        s2.hw1_state = Some(ProviderState::Revoked);
        assert_eq!(s2.resolve(Knob::Boost).reason.as_deref(), Some("revoked provider"));
        s2.hw1_state = None;
        assert_eq!(s2.resolve(Knob::Boost).reason.as_deref(), Some("provider not installed"));
        assert_eq!(s2.resolve(Knob::Boost).backend, "none");
    }

    #[test]
    fn bounds_intersect_and_never_clamp() {
        let t = &hw_bounds::ONEXPLAYER_3;
        assert_eq!(tdp_bounds(3, 15, None).unwrap(), (3, 15));
        assert_eq!(tdp_bounds(1, 100, None).unwrap(), (3, 60), "hard RAPL limits");
        assert_eq!(tdp_bounds(4, 60, Some(t)).unwrap(), (5, 52), "device entry and admin cap");
        assert_eq!(tdp_bounds(53, 60, Some(t)).unwrap_err().code, ErrorCode::Enotsup);
        assert_eq!(charge_bounds(10, 100, None).unwrap(), (20, 100), "hard 20 % floor");
        assert_eq!(charge_bounds(10, 100, Some(t)).unwrap(), (50, 100));
        assert_eq!(out_of_range("x", 1, 2, 3).code, ErrorCode::Einval);
    }
}
