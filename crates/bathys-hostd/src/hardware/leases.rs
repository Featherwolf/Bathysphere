// SPDX-License-Identifier: GPL-2.0-or-later
//! The lease table (§4 "Hardware leases"): at most one plugin holds each leased knob (`governor`,
//! `energy`, `boost`, `epp`, `cpuLimits`, `socBalance`, `gpuRange`, `fan`, `chargeBehaviour`).
//!
//! A successful set or an accepted `system.profiles` rule takes the lease; another plugin's set
//! fails with `EBUSY` naming the holder. Leases live in memory only: they end at hostd shutdown
//! (and in a crash, the provider's leases end with hostd's bus name). Restoring the knob when a
//! lease ends is the service's job; this table only records who holds what.

use std::collections::BTreeMap;

use bathys_proto::hardware::Knob;

use crate::types::PluginId;

/// One lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    /// The holder.
    pub plugin: PluginId,
    /// Taken (or kept) by the holder's `system.profiles` rules; `system.profiles.clear` ends it.
    pub via_rules: bool,
}

/// Knob → lease.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Leases {
    map: BTreeMap<Knob, Lease>,
}

impl Leases {
    /// The holder of `knob`.
    pub fn holder(&self, knob: Knob) -> Option<&PluginId> {
        self.map.get(&knob).map(|l| &l.plugin)
    }

    /// The lease of `knob`.
    pub fn get(&self, knob: Knob) -> Option<&Lease> {
        self.map.get(&knob)
    }

    /// `Err(holder)` when another plugin holds `knob`.
    pub fn check(&self, knob: Knob, plugin: &PluginId) -> Result<(), PluginId> {
        match self.map.get(&knob) {
            Some(l) if &l.plugin != plugin => Err(l.plugin.clone()),
            _ => Ok(()),
        }
    }

    /// Give `knob` to `plugin` (only for leased knobs). A lease already held through rules keeps
    /// that mark.
    pub fn take(&mut self, knob: Knob, plugin: &PluginId, via_rules: bool) {
        if !knob.is_leased() {
            return;
        }
        let keep_rules = self.map.get(&knob).is_some_and(|l| &l.plugin == plugin && l.via_rules);
        self.map.insert(knob, Lease { plugin: plugin.clone(), via_rules: via_rules || keep_rules });
    }

    /// End the lease of `knob`.
    pub fn end(&mut self, knob: Knob) -> Option<Lease> {
        self.map.remove(&knob)
    }

    /// The knobs `plugin` holds.
    pub fn of(&self, plugin: &PluginId) -> Vec<Knob> {
        self.map.iter().filter(|(_, l)| &l.plugin == plugin).map(|(k, _)| *k).collect()
    }

    /// Every lease.
    pub fn all(&self) -> Vec<(Knob, Lease)> {
        self.map.iter().map(|(k, l)| (*k, l.clone())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_per_knob() {
        let a = PluginId::new("io.example.lease.a").unwrap();
        let b = PluginId::new("io.example.lease.b").unwrap();
        let mut t = Leases::default();
        t.take(Knob::Fan, &a, false);
        assert_eq!(t.check(Knob::Fan, &b), Err(a.clone()));
        assert_eq!(t.check(Knob::Fan, &a), Ok(()));
        t.take(Knob::Tdp, &a, false);
        assert_eq!(t.holder(Knob::Tdp), None, "Steam-owned knobs have no lease");
        t.take(Knob::Boost, &a, true);
        t.take(Knob::Boost, &a, false);
        assert!(t.get(Knob::Boost).unwrap().via_rules, "a set keeps the rules' hold");
        assert_eq!(t.of(&a), vec![Knob::Boost, Knob::Fan]);
        assert_eq!(t.end(Knob::Fan).map(|l| l.plugin), Some(a.clone()));
        assert_eq!(t.check(Knob::Fan, &b), Ok(()));
    }
}
