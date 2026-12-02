// SPDX-License-Identifier: MIT
//! Phase H hardware vocabulary (§4 leases and confirms, §5.3, §11): knobs, their backends,
//! owners, permissions and host confirms, and the reasons of `hardware.changed`.

use serde::{Deserialize, Serialize};

use crate::manifest::Permission;

/// Who owns a knob (§11.2 "Owner").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Ownership {
    /// Steam sets it too (Quick Access › Performance); the last writer wins.
    Steam,
    /// One plugin at a time holds a lease (§4); another plugin's write → `EBUSY`.
    Lease,
    /// Read only.
    ReadOnly,
}

/// A §11.2 knob id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Knob {
    /// TDP limit.
    Tdp,
    /// GPU performance level.
    Gpu,
    /// GPU power profile.
    GpuPowerProfile,
    /// Performance profile.
    Profile,
    /// CPU boost.
    CpuBoost,
    /// Battery charge limit.
    ChargeLimit,
    /// CPU scaling governor.
    Governor,
    /// power-profiles-daemon hold.
    Energy,
    /// Short-term power limit (PL2).
    Boost,
    /// CPU energy-performance preference.
    Epp,
    /// CPU performance limits.
    CpuLimits,
    /// SoC power balance.
    SocBalance,
    /// GPU clock range used while the level is `auto`.
    GpuRange,
    /// Fan mode.
    Fan,
    /// Battery charge behaviour.
    ChargeBehaviour,
    /// Package power (read only).
    PackagePower,
}

impl Knob {
    /// Every knob in §11.2 order.
    pub const ALL: [Knob; 16] = [
        Knob::Tdp,
        Knob::Gpu,
        Knob::GpuPowerProfile,
        Knob::Profile,
        Knob::CpuBoost,
        Knob::ChargeLimit,
        Knob::Governor,
        Knob::Energy,
        Knob::Boost,
        Knob::Epp,
        Knob::CpuLimits,
        Knob::SocBalance,
        Knob::GpuRange,
        Knob::Fan,
        Knob::ChargeBehaviour,
        Knob::PackagePower,
    ];

    /// Wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Knob::Tdp => "tdp",
            Knob::Gpu => "gpu",
            Knob::GpuPowerProfile => "gpuPowerProfile",
            Knob::Profile => "profile",
            Knob::CpuBoost => "cpuBoost",
            Knob::ChargeLimit => "chargeLimit",
            Knob::Governor => "governor",
            Knob::Energy => "energy",
            Knob::Boost => "boost",
            Knob::Epp => "epp",
            Knob::CpuLimits => "cpuLimits",
            Knob::SocBalance => "socBalance",
            Knob::GpuRange => "gpuRange",
            Knob::Fan => "fan",
            Knob::ChargeBehaviour => "chargeBehaviour",
            Knob::PackagePower => "packagePower",
        }
    }

    /// Parse a wire name.
    pub fn from_name(s: &str) -> Option<Knob> {
        Knob::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// Who owns it.
    pub const fn ownership(self) -> Ownership {
        match self {
            Knob::Tdp | Knob::Gpu | Knob::GpuPowerProfile | Knob::Profile | Knob::CpuBoost | Knob::ChargeLimit => Ownership::Steam,
            Knob::PackagePower => Ownership::ReadOnly,
            _ => Ownership::Lease,
        }
    }

    /// Is it a leased knob (`system.hardware.release`, `hardware.*` ops)?
    pub const fn is_leased(self) -> bool {
        matches!(self.ownership(), Ownership::Lease)
    }

    /// The permission its methods need.
    pub const fn permission(self) -> Permission {
        match self {
            Knob::Tdp
            | Knob::Gpu
            | Knob::GpuPowerProfile
            | Knob::Profile
            | Knob::CpuBoost
            | Knob::Governor
            | Knob::Energy
            | Knob::Boost => Permission::SystemPerformance,
            Knob::ChargeLimit | Knob::ChargeBehaviour => Permission::SystemBattery,
            Knob::Fan => Permission::SystemFan,
            Knob::Epp | Knob::CpuLimits | Knob::SocBalance | Knob::GpuRange | Knob::PackagePower => Permission::SystemPowerAdvanced,
        }
    }

    /// The host confirm a write may need (§4), in the §11.2 table's words.
    pub const fn confirm(self) -> Option<&'static str> {
        match self {
            Knob::ChargeLimit => Some("first limit below 80"),
            Knob::Fan => Some("first non-default mode"),
            Knob::ChargeBehaviour => Some("first non-`auto` value"),
            _ => None,
        }
    }

    /// The broker `set` method (`None` for the read-only knob).
    pub const fn set_method(self) -> Option<&'static str> {
        Some(match self {
            Knob::Tdp => "system.tdp.set",
            Knob::Gpu => "system.gpu.set",
            Knob::GpuPowerProfile => "system.gpu.powerProfile.set",
            Knob::Profile => "system.profile.set",
            Knob::CpuBoost => "system.cpuBoost.set",
            Knob::ChargeLimit => "system.chargeLimit.set",
            Knob::Governor => "system.cpuGovernor.set",
            Knob::Energy => "system.energy.set",
            Knob::Boost => "system.boost.set",
            Knob::Epp => "system.epp.set",
            Knob::CpuLimits => "system.cpuLimits.set",
            Knob::SocBalance => "system.socBalance.set",
            Knob::GpuRange => "system.gpu.range.set",
            Knob::Fan => "system.fan.set",
            Knob::ChargeBehaviour => "system.chargeBehaviour.set",
            Knob::PackagePower => return None,
        })
    }

    /// The knob a `system.*.set` method writes.
    pub fn of_set_method(method: &str) -> Option<Knob> {
        Knob::ALL.into_iter().find(|k| k.set_method() == Some(method))
    }
}

impl std::fmt::Display for Knob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `hardware.changed.reason` (§5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ChangeReason {
    /// The plugin's lease ended.
    LeaseEnded,
    /// A `system.profiles` rule applied.
    Rule,
    /// A read-back mismatched.
    NotApplied,
    /// A backend property changed.
    Changed,
    /// The knob became available.
    Available,
    /// The knob became unavailable.
    Unavailable,
    /// Provider: re-applied after a power-source change.
    ReassertedAc,
    /// Provider: re-applied after resume.
    ReassertedResume,
    /// Provider: someone else wrote the knob.
    Overridden,
    /// Provider: held value above the battery maximum (§11.4).
    CappedBattery,
    /// Provider: the sustained limit rose with the target.
    RaisedWithSustained,
    /// Provider revert: temperature.
    RevertedTemperature,
    /// Provider revert: sensor failure.
    RevertedSensor,
    /// Provider revert: sleep.
    RevertedSleep,
    /// Provider revert: hostd disconnected.
    RevertedDisconnect,
    /// Provider revert: provider stopped.
    RevertedStop,
}

impl ChangeReason {
    /// Every reason in §5.2 order.
    pub const ALL: [ChangeReason; 16] = [
        ChangeReason::LeaseEnded,
        ChangeReason::Rule,
        ChangeReason::NotApplied,
        ChangeReason::Changed,
        ChangeReason::Available,
        ChangeReason::Unavailable,
        ChangeReason::ReassertedAc,
        ChangeReason::ReassertedResume,
        ChangeReason::Overridden,
        ChangeReason::CappedBattery,
        ChangeReason::RaisedWithSustained,
        ChangeReason::RevertedTemperature,
        ChangeReason::RevertedSensor,
        ChangeReason::RevertedSleep,
        ChangeReason::RevertedDisconnect,
        ChangeReason::RevertedStop,
    ];

    /// Wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            ChangeReason::LeaseEnded => "lease-ended",
            ChangeReason::Rule => "rule",
            ChangeReason::NotApplied => "not-applied",
            ChangeReason::Changed => "changed",
            ChangeReason::Available => "available",
            ChangeReason::Unavailable => "unavailable",
            ChangeReason::ReassertedAc => "reasserted-ac",
            ChangeReason::ReassertedResume => "reasserted-resume",
            ChangeReason::Overridden => "overridden",
            ChangeReason::CappedBattery => "capped-battery",
            ChangeReason::RaisedWithSustained => "raised-with-sustained",
            ChangeReason::RevertedTemperature => "reverted-temperature",
            ChangeReason::RevertedSensor => "reverted-sensor",
            ChangeReason::RevertedSleep => "reverted-sleep",
            ChangeReason::RevertedDisconnect => "reverted-disconnect",
            ChangeReason::RevertedStop => "reverted-stop",
        }
    }
}

/// `backend` of `system.hardware.get` and `health.hardware.knobs`: `steamos-manager`,
/// `steamos-manager-remote:<bus name>`, `ppd`, `tuned-ppd`, `provider` or `none`.
pub fn is_backend(s: &str) -> bool {
    matches!(s, "steamos-manager" | "ppd" | "tuned-ppd" | "provider" | "none")
        || s.strip_prefix("steamos-manager-remote:").is_some_and(is_bus_name)
}

/// A well-known D-Bus bus name (`a.b` …, elements `[A-Za-z0-9_-]`, not starting with a digit,
/// ≤ 255 chars) or a unique name (`:1.42`).
pub fn is_bus_name(s: &str) -> bool {
    if s.is_empty() || s.len() > 255 {
        return false;
    }
    let (unique, rest) = match s.strip_prefix(':') {
        Some(r) => (true, r),
        None => (false, s),
    };
    let parts: Vec<&str> = rest.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
                && (unique || !p.as_bytes()[0].is_ascii_digit())
        })
}

/// Hard limits compiled into hostd and every provider (§11.3).
pub mod hard_limits {
    /// RAPL power limits, mW.
    pub const RAPL_MW: (u32, u32) = (3_000, 60_000);
    /// Charge threshold, %.
    pub const CHARGE_PCT: (u32, u32) = (20, 100);
    /// Fan duty.
    pub const FAN_DUTY: (u32, u32) = (80, 255);
    /// `max_perf_pct` minimum.
    pub const MIN_MAX_PERF_PCT: u32 = 30;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> &'static str {
        include_str!("../../../docs/spec/SPEC.md")
    }

    #[test]
    fn knob_table_matches_spec() {
        let s = spec();
        let t = &s[s.find("| Knob | Backend, in order | Owner | Permission | Host confirm (§4) |").unwrap()..];
        let rows: Vec<Vec<String>> = t
            .lines()
            .skip(2)
            .take_while(|l| l.starts_with('|'))
            .map(|l| l.trim_matches('|').split(" | ").map(|c| c.trim().to_owned()).collect())
            .collect();
        let names: Vec<String> = rows.iter().map(|r| r[0].split('`').nth(1).unwrap().to_owned()).collect();
        let ours: Vec<&str> = Knob::ALL.iter().map(|k| k.as_str()).collect();
        assert_eq!(names, ours);
        for (r, k) in rows.iter().zip(Knob::ALL) {
            let owner = match k.ownership() {
                Ownership::Steam => "Steam",
                Ownership::Lease => "lease",
                Ownership::ReadOnly => "–",
            };
            assert_eq!(r[2], owner, "{k}");
            assert_eq!(r[3], k.permission().as_str(), "{k}");
            assert_eq!(r[4], k.confirm().unwrap_or("–"), "{k}");
            assert_eq!(serde_json::to_value(k).unwrap(), serde_json::json!(k.as_str()));
            assert_eq!(Knob::from_name(k.as_str()), Some(k));
            if let Some(m) = k.set_method() {
                let spec = crate::caps::method_spec(m).unwrap();
                assert_eq!(spec.permission, Some(k.permission()), "{m}");
                assert_eq!(Knob::of_set_method(m), Some(k));
                assert!(crate::caps::SYSTEM_SET_METHODS.contains(&m), "{m}");
            }
        }
        let hw = &s[s.find("- `system.hardware.get`: `knob` ∈").unwrap()..];
        let hw = &hw[..hw.find("; `backend`").unwrap()];
        let listed: Vec<&str> = hw.split('`').skip(1).step_by(2).skip(2).collect();
        assert_eq!(listed, ours);
    }

    #[test]
    fn reasons_match_spec() {
        let s = spec();
        let p = &s[s.find("`hardware.changed`: `knob` is a §11.2 knob id").unwrap()..];
        let p = &p[..p.find("(§11.5;").unwrap()];
        let names: Vec<&str> = p.split('`').skip(1).step_by(2).skip(3).collect();
        let ours: Vec<&str> = ChangeReason::ALL.iter().map(|r| r.as_str()).collect();
        assert_eq!(names, ours);
        for r in ChangeReason::ALL {
            assert_eq!(serde_json::to_value(r).unwrap(), serde_json::json!(r.as_str()));
        }
    }

    #[test]
    fn names() {
        assert!(is_backend("steamos-manager-remote:io.github.featherwolf.Bathysphere.Hw1.Tdp"));
        assert!(is_backend("ppd") && !is_backend("steamos-manager-remote:") && !is_backend("hhd"));
        assert!(is_bus_name(":1.42") && is_bus_name("local.oxp3.Tdp") && !is_bus_name("1a.b") && !is_bus_name("a"));
        let s = spec();
        assert!(s.contains("RAPL 3,000–60,000 mW") && s.contains("charge threshold 20–100 %") && s.contains("fan duty 80–255"));
        assert!(s.contains("`max_perf_pct` ≥ 30"));
    }
}
