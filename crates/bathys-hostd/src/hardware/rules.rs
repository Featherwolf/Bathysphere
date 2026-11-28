// SPDX-License-Identifier: GPL-2.0-or-later
//! `system.profiles` rule evaluation (§11.8), pure: which rule wins for a context.
//!
//! Context: the most recent running app (app started and stopped), the power source (`power.ac`
//! after its 2 s debounce) and which `batteryBelow` thresholds the battery is below, with a
//! 2-point hysteresis (below `T` once the percent drops under `T`; no longer below once it is at
//! least `T + 2`).
//!
//! Precedence (§11.8): app and batteryBelow, app and power, app, batteryBelow, power, the rule
//! with an empty `when`. A rule matches when every condition it names holds. Inside one class the
//! lowest matching `batteryBelow` wins (the most specific), then a rule that also names `power`,
//! then list order. A rule naming app, power and batteryBelow is in the first class.

use std::collections::{BTreeMap, BTreeSet};

use bathys_proto::rpc::broker::{HardwareRule, PowerSource, RuleWhen};

use crate::types::AppId;

/// What rules are evaluated against.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RuleContext {
    /// The most recent running app.
    pub app: Option<AppId>,
    /// On AC (after the debounce).
    pub on_ac: bool,
    /// Thresholds the battery is below now (hysteresis applied).
    pub below: BTreeSet<u32>,
}

fn class(w: &RuleWhen) -> u8 {
    match (w.app.is_some(), w.battery_below.is_some(), w.power.is_some()) {
        (true, true, _) => 0,
        (true, false, true) => 1,
        (true, false, false) => 2,
        (false, true, _) => 3,
        (false, false, true) => 4,
        (false, false, false) => 5,
    }
}

/// Does `w` hold in `ctx`?
pub fn matches(w: &RuleWhen, ctx: &RuleContext) -> bool {
    if let Some(a) = w.app {
        if ctx.app != Some(a) {
            return false;
        }
    }
    if let Some(p) = w.power {
        if (p == PowerSource::Ac) != ctx.on_ac {
            return false;
        }
    }
    if let Some(t) = w.battery_below {
        if !ctx.below.contains(&t) {
            return false;
        }
    }
    true
}

/// The winning rule, if any matches.
pub fn winner<'a>(rules: &'a [HardwareRule], ctx: &RuleContext) -> Option<&'a HardwareRule> {
    rules
        .iter()
        .enumerate()
        .filter(|(_, r)| matches(&r.when, ctx))
        .min_by_key(|(i, r)| (class(&r.when), r.when.battery_below.unwrap_or(u32::MAX), r.when.power.is_none(), *i))
        .map(|(_, r)| r)
}

/// Every `batteryBelow` threshold of `rules`.
pub fn thresholds<'a>(rules: impl IntoIterator<Item = &'a HardwareRule>) -> BTreeSet<u32> {
    rules.into_iter().filter_map(|r| r.when.battery_below).collect()
}

/// The 2-point hysteresis of `batteryBelow` (module docs).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatteryTracker {
    below: BTreeMap<u32, bool>,
}

/// The hysteresis width in percentage points.
pub const HYSTERESIS: u32 = 2;

impl BatteryTracker {
    /// Feed the current percent (`None`: no battery) for `thresholds`. Returns `true` when a
    /// threshold was crossed (a rule trigger).
    pub fn update(&mut self, percent: Option<u8>, thresholds: &BTreeSet<u32>) -> bool {
        self.below.retain(|t, _| thresholds.contains(t));
        let mut crossed = false;
        for t in thresholds {
            let now = match percent {
                None => false,
                Some(p) => {
                    let p = u32::from(p);
                    match self.below.get(t) {
                        Some(true) => p < t + HYSTERESIS,
                        _ => p < *t,
                    }
                }
            };
            let before = self.below.insert(*t, now);
            if before.is_some_and(|b| b != now) {
                crossed = true;
            }
        }
        crossed
    }

    /// Thresholds the battery is below now.
    pub fn below(&self) -> BTreeSet<u32> {
        self.below.iter().filter(|(_, b)| **b).map(|(t, _)| *t).collect()
    }
}

/// The running apps in start order; the most recent is the rules' app (§11.8).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppTracker {
    order: Vec<AppId>,
}

impl AppTracker {
    /// `app.started`.
    pub fn started(&mut self, appid: AppId) {
        self.order.retain(|a| *a != appid);
        self.order.push(appid);
    }

    /// `app.stopped`.
    pub fn stopped(&mut self, appid: AppId) {
        self.order.retain(|a| *a != appid);
    }

    /// The full running set (`steam.apps.running`): drop apps that stopped, append new ones.
    pub fn running(&mut self, appids: &[AppId]) {
        self.order.retain(|a| appids.contains(a));
        for a in appids {
            if !self.order.contains(a) {
                self.order.push(*a);
            }
        }
    }

    /// The most recent running app.
    pub fn current(&self) -> Option<AppId> {
        self.order.last().copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rules(v: serde_json::Value) -> Vec<HardwareRule> {
        serde_json::from_value(v).unwrap()
    }

    fn app(n: u32) -> AppId {
        serde_json::from_value(json!(n)).unwrap()
    }

    #[test]
    fn precedence_follows_the_spec() {
        let rs = rules(json!([
            {"id": "base", "when": {}, "set": {"fan": "auto"}},
            {"id": "ac", "when": {"power": "ac"}, "set": {"fan": "max"}},
            {"id": "low", "when": {"batteryBelow": 20}, "set": {"fan": "quiet"}},
            {"id": "lower", "when": {"batteryBelow": 10}, "set": {"fan": "quiet"}},
            {"id": "game", "when": {"app": 570}, "set": {"fan": "max"}},
            {"id": "game-ac", "when": {"app": 570, "power": "ac"}, "set": {"fan": "max"}},
            {"id": "game-low", "when": {"app": 570, "batteryBelow": 20}, "set": {"fan": "quiet"}}
        ]));
        let mut ctx = RuleContext::default();
        let w = |ctx: &RuleContext| winner(&rs, ctx).map(|r| r.id.clone());
        assert_eq!(w(&ctx).as_deref(), Some("base"));
        ctx.on_ac = true;
        assert_eq!(w(&ctx).as_deref(), Some("ac"));
        ctx.below.insert(20);
        assert_eq!(w(&ctx).as_deref(), Some("low"), "batteryBelow beats power");
        ctx.below.insert(10);
        assert_eq!(w(&ctx).as_deref(), Some("lower"), "the lowest threshold wins");
        ctx.below.clear();
        ctx.app = Some(app(570));
        assert_eq!(w(&ctx).as_deref(), Some("game-ac"), "app and power beats app");
        ctx.on_ac = false;
        assert_eq!(w(&ctx).as_deref(), Some("game"));
        ctx.below.insert(20);
        assert_eq!(w(&ctx).as_deref(), Some("game-low"), "app and batteryBelow wins over everything");
        ctx.app = Some(app(10));
        assert_eq!(w(&ctx).as_deref(), Some("low"), "another app: the app rules do not match");
        assert_eq!(
            winner(&rules(json!([{"id": "x", "when": {"app": 1}, "set": {"fan": "max"}}])), &RuleContext::default()),
            None
        );
    }

    #[test]
    fn hysteresis_is_two_points() {
        let t: BTreeSet<u32> = [20].into();
        let mut b = BatteryTracker::default();
        assert!(!b.update(Some(50), &t));
        assert!(b.below().is_empty());
        assert!(b.update(Some(19), &t), "crossing down");
        assert!(!b.update(Some(20), &t));
        assert!(!b.update(Some(21), &t), "still below until 22");
        assert_eq!(b.below(), t);
        assert!(b.update(Some(22), &t), "crossing up");
        assert!(b.below().is_empty());
        assert!(!b.update(Some(20), &t), "20 is not below 20");
        assert!(!b.update(None, &[20].into()) && b.below().is_empty());
    }

    #[test]
    fn most_recent_app() {
        let mut a = AppTracker::default();
        a.started(app(1));
        a.started(app(2));
        assert_eq!(a.current(), Some(app(2)));
        a.stopped(app(2));
        assert_eq!(a.current(), Some(app(1)));
        a.running(&[app(3), app(1)]);
        assert_eq!(a.current(), Some(app(3)));
        a.running(&[]);
        assert_eq!(a.current(), None);
    }
}
