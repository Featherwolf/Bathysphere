// SPDX-License-Identifier: GPL-2.0-or-later
//! hostd's own, independent hardware bounds table (SPEC §11.3, design §3.4).
//!
//! A Hw1 provider publishes its bounds (`Describe`, the `*Min`/`*Max` properties); hostd
//! keeps this compiled copy of the same numbers, keyed by the provider's `DeviceId` and
//! the DMI identity, and uses the **intersection**: a value outside either is `EINVAL`
//! and nothing is sent. A provider whose range is wider than this table makes health warn
//! ([`DeviceBounds::wider_than_table`]). A provider whose `DeviceId` is not in this table is
//! not recognised at all (SPEC §11.5 versioning).
//!
//! Tiers (§11.3): [`hard`] limits per knob kind, then the device entry (the session
//! envelope). The admin envelope (`/etc/<provider>/limits.toml`) is the provider's; hostd
//! accepts a sustained maximum above the battery envelope only up to
//! [`DeviceBounds::sustained_ac_admin_cap_w`]. Bounds never come from register values,
//! the network, the caller or the catalog.

use std::ops::RangeInclusive;

/// Hard limits per knob kind (SPEC §11.3), compiled into hostd and every provider.
pub mod hard {
    use std::ops::RangeInclusive;

    /// Any RAPL power limit, in mW (at least one power unit; never 0 W).
    pub const RAPL_MW: RangeInclusive<u32> = 3_000..=60_000;
    /// The battery's end-of-charge threshold, in percent.
    pub const CHARGE_PERCENT: RangeInclusive<u32> = 20..=100;
    /// Manual fan duty (`pwm1`).
    pub const FAN_DUTY: RangeInclusive<u32> = 80..=255;
    /// The smallest intel_pstate `max_perf_pct`.
    pub const MAX_PERF_PCT_MIN: u32 = 30;
    /// Charge behaviours that may ever be offered (§11.9: never `inhibit-charge` or
    /// `force-discharge`).
    pub const CHARGE_BEHAVIOURS: [&str; 2] = ["auto", "inhibit-charge-awake"];
}

/// The exact DMI identity a device entry matches (`/sys/class/dmi/id/{sys_vendor,product_name}`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Dmi {
    /// `sys_vendor`.
    pub sys_vendor: &'static str,
    /// `product_name`.
    pub product_name: &'static str,
}

/// One compiled device entry. Every number cites its source in a comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceBounds {
    /// The id a provider reports as `Provider1.DeviceId`.
    pub id: &'static str,
    /// Exact DMI match.
    pub dmi: Dmi,
    /// Sustained power (PL1, `TdpLimit1`) on battery, in W.
    pub sustained_w: RangeInclusive<u32>,
    /// The most an admin AC-only sustained limit may reach, in W.
    pub sustained_ac_admin_cap_w: u32,
    /// Boost power (PL2), in W, in any mode.
    pub boost_w: RangeInclusive<u32>,
    /// The PL2 that `firmware` mode and lease end restore, in W.
    pub boost_default_w: u32,
    /// The largest `follow` offset, in W.
    pub boost_offset_max_w: u32,
    /// The smallest `max_perf_pct`.
    pub max_perf_pct_min: u32,
    /// The largest `min_perf_pct` (accepted on AC only).
    pub min_perf_pct_ac_only_max: u32,
    /// SoC slider balance.
    pub soc_balance: RangeInclusive<u32>,
    /// SoC slider offset.
    pub soc_offset: RangeInclusive<u32>,
    /// End-of-charge threshold, in percent.
    pub charge_percent: RangeInclusive<u32>,
    /// Charge behaviours this device may offer.
    pub charge_behaviours: &'static [&'static str],
    /// Fan modes this device may offer (a Hw1 provider's `FanMode1`).
    pub fan_modes: &'static [&'static str],
    /// The manual duty of `quiet`.
    pub fan_quiet_pwm: u32,
    /// Package temperature at which the fan returns to auto, in °C.
    pub fan_revert_c: u32,
    /// How long `quiet` is refused after a temperature revert, in s.
    pub fan_cooldown_s: u32,
}

/// The ONEXPLAYER 3 (Intel Panther Lake) entry, the same numbers as `oxp3-hwd`'s.
pub const ONEXPLAYER_3: DeviceBounds = DeviceBounds {
    id: "onexplayer-3",
    // OXP3Deck DESIGN.md:878-880; oxpec v7.4-rc4 DMI table (`ONE-NETBOOK`, `ONEXPLAYER 3`).
    dmi: Dmi {
        sys_vendor: "ONE-NETBOOK",
        product_name: "ONEXPLAYER 3",
    },
    // OEM presets 5/17/35 W and the 35 W sustained spec (OXD:825-826, 874-876).
    sustained_w: 5..=35,
    // Opt-in, AC only, via /etc; OXP3Deck "extended" = firmware PL2 (OXD:877-878).
    sustained_ac_admin_cap_w: 52,
    // Firmware boot PL2 52 W, BIOS 5.09 (OXD:812-816, 885-889); never read from registers.
    boost_w: 5..=52,
    boost_default_w: 52,
    // Derived: the boost maximum minus the sustained minimum; a provider may publish less.
    boost_offset_max_w: 47,
    // OXP3Deck rules (max_perf_pct >= 30; min_perf_pct <= 50 on AC only).
    max_perf_pct_min: 30,
    min_perf_pct_ac_only_max: 50,
    // OXD:1753-1754; the kernel refuses 0 and 6 (soc_slider.c slider_def_balance_set).
    soc_balance: 1..=5,
    soc_offset: 0..=3,
    // oxp3deck-map I1: 50..100, default 100.
    charge_percent: 50..=100,
    // OXD:1949-1955.
    charge_behaviours: &["auto", "inhibit-charge-awake"],
    // OXP3Deck extras.py fan modes; oxpec pwm1_enable 2 = auto, 1 = manual, 0 = full.
    fan_modes: &["auto", "quiet", "max"],
    fan_quiet_pwm: 102,
    fan_revert_c: 90,
    fan_cooldown_s: 600,
};

/// Every compiled entry.
pub const DEVICES: &[DeviceBounds] = &[ONEXPLAYER_3];

/// The entry whose id is `device_id`.
pub fn by_id(device_id: &str) -> Option<&'static DeviceBounds> {
    DEVICES.iter().find(|d| d.id == device_id)
}

/// The entry that matches this DMI identity exactly.
pub fn for_dmi(sys_vendor: &str, product_name: &str) -> Option<&'static DeviceBounds> {
    DEVICES
        .iter()
        .find(|d| d.dmi.sys_vendor == sys_vendor && d.dmi.product_name == product_name)
}

/// `a ∩ b`, or `None` when they do not overlap.
pub fn intersect(a: &RangeInclusive<u32>, b: &RangeInclusive<u32>) -> Option<RangeInclusive<u32>> {
    let lo = *a.start().max(b.start());
    let hi = *a.end().min(b.end());
    (lo <= hi).then_some(lo..=hi)
}

impl DeviceBounds {
    /// The table's range for a knob's main number (`Describe` `min`/`max`), in the unit
    /// Hw1 uses for it; `None` for knobs without a numeric range here (the GPU range is the
    /// kernel's).
    pub fn knob_range(&self, knob: &str) -> Option<RangeInclusive<u32>> {
        match knob {
            "tdp" => Some(*self.sustained_w.start()..=self.sustained_ac_admin_cap_w),
            "boost" => Some(self.boost_w.clone()),
            "cpuLimits" => Some(self.max_perf_pct_min.max(hard::MAX_PERF_PCT_MIN)..=100),
            "socBalance" => Some(self.soc_balance.clone()),
            "chargeLimit" => intersect(&self.charge_percent, &hard::CHARGE_PERCENT),
            _ => None,
        }
    }

    /// A provider's published `[min, max]` for `knob` that is wider than this table: the
    /// health warning of §11.3 (hostd then uses the intersection).
    pub fn wider_than_table(&self, knob: &str, min: u32, max: u32) -> Option<String> {
        let ours = self.knob_range(knob)?;
        (min < *ours.start() || max > *ours.end()).then(|| {
            format!(
                "provider range for {knob} [{min}, {max}] is wider than hostd's [{}, {}] for {}",
                ours.start(),
                ours.end(),
                self.id
            )
        })
    }

    /// Check that every compiled number lies inside its kind's hard limits (CI runs this).
    pub fn check_hard_limits(&self) -> Result<(), String> {
        let w_in = |w: u32| hard::RAPL_MW.contains(&(w * 1000));
        for (what, w) in [
            ("sustained min", *self.sustained_w.start()),
            ("sustained max", *self.sustained_w.end()),
            ("sustained admin cap", self.sustained_ac_admin_cap_w),
            ("boost min", *self.boost_w.start()),
            ("boost max", *self.boost_w.end()),
            ("boost default", self.boost_default_w),
        ] {
            if !w_in(w) {
                return Err(format!(
                    "{}: {what} {w} W outside the RAPL hard limits",
                    self.id
                ));
            }
        }
        if !self.boost_w.contains(&self.boost_default_w) {
            return Err(format!(
                "{}: boost default outside the boost range",
                self.id
            ));
        }
        if self.sustained_ac_admin_cap_w > *self.boost_w.end() {
            return Err(format!("{}: admin cap above the boost maximum", self.id));
        }
        if self.max_perf_pct_min < hard::MAX_PERF_PCT_MIN {
            return Err(format!("{}: max_perf_pct minimum below 30", self.id));
        }
        if !hard::CHARGE_PERCENT.contains(self.charge_percent.start()) {
            return Err(format!("{}: charge minimum outside 20..100", self.id));
        }
        if !hard::FAN_DUTY.contains(&self.fan_quiet_pwm) {
            return Err(format!("{}: quiet duty outside 80..255", self.id));
        }
        if self
            .charge_behaviours
            .iter()
            .any(|b| !hard::CHARGE_BEHAVIOURS.contains(b))
        {
            return Err(format!(
                "{}: a charge behaviour that is never offered",
                self.id
            ));
        }
        if *self.soc_balance.start() == 0
            || *self.soc_balance.end() >= 6
            || *self.soc_offset.end() > 6
        {
            return Err(format!("{}: SoC values the kernel refuses", self.id));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_inside_hard_limits() {
        for d in DEVICES {
            d.check_hard_limits().unwrap();
        }
        let mut bad = ONEXPLAYER_3.clone();
        bad.boost_w = 0..=52;
        assert!(bad.check_hard_limits().is_err());
        let mut bad = ONEXPLAYER_3.clone();
        bad.charge_behaviours = &["auto", "inhibit-charge"];
        assert!(bad.check_hard_limits().is_err());
    }

    #[test]
    fn lookups_and_intersection() {
        assert_eq!(by_id("onexplayer-3").unwrap().id, "onexplayer-3");
        assert!(by_id("steam-deck").is_none());
        assert!(for_dmi("ONE-NETBOOK", "ONEXPLAYER 3").is_some());
        assert!(for_dmi("ONE-NETBOOK", "ONEXPLAYER 3 PRO").is_none());
        assert_eq!(intersect(&(5..=52), &(3..=40)), Some(5..=40));
        assert_eq!(intersect(&(5..=10), &(11..=40)), None);
        let d = &ONEXPLAYER_3;
        assert_eq!(d.knob_range("boost"), Some(5..=52));
        assert_eq!(d.knob_range("chargeLimit"), Some(50..=100));
        assert!(d.wider_than_table("boost", 5, 52).is_none());
        assert!(d.wider_than_table("boost", 5, 60).is_some());
        assert!(d.wider_than_table("socBalance", 0, 5).is_some());
        assert!(d.wider_than_table("fan", 0, 0).is_none());
    }
}
