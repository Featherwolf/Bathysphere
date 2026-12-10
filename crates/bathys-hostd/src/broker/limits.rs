// SPDX-License-Identifier: GPL-2.0-or-later
//! Per-plugin call limits (§4 "Broker", §5.3): the broker's token bucket (50/s, burst 200),
//! the per-method rate windows of `caps::RATE_LIMITS`, the in-flight counts of
//! `caps::IN_FLIGHT_LIMITS`, and user activations with their windows (`caps::ACTIVATION_WINDOWS`),
//! whose clocks do not run while a host dialog of the plugin is open.
//!
//! Everything here uses `tokio::time::Instant`, so tests pause and advance time.
//!
//! - The bucket and the rate windows belong to the plugin and survive sandbox restarts (a crash
//!   loop does not refill a toast budget).
//! - In-flight counts belong to one sandbox run ([`RunId`]); [`Limiter::run_ended`] drops them,
//!   so calls a dead run left behind never block the next run. A guard of an ended run releases
//!   into its own detached counter.
//! - One activation slot per plugin: a user action that counts for some gated method replaces
//!   the previous one; a gated method consumes it (one activation allows one such call). Apart
//!   from it, each activation that counts for `ui.navigate` may close Steam's side menus once
//!   ([`Limiter::take_side_menus`]), consumed by another call or not.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::time::{Duration, Instant};

use bathys_proto::caps::{self, ACTIVATION_WINDOWS, IN_FLIGHT_LIMITS, RATE_LIMITS};
use bathys_proto::rpc::broker::limits::{CALLS_PER_SECOND, CALL_BURST};

use super::UserActivation;
use crate::types::{PluginId, RunId};

/// Rate-window keys kept before empty windows are swept (per-instance `ui.refresh` keys are
/// plugin-chosen).
const MAX_WINDOW_KEYS: usize = 256;

/// The broker's token bucket: [`CALL_BURST`] tokens, refilled at [`CALLS_PER_SECOND`].
#[derive(Debug)]
struct TokenBucket {
    tokens: f64,
    refilled: Instant,
}

impl TokenBucket {
    fn new(now: Instant) -> TokenBucket {
        TokenBucket { tokens: f64::from(CALL_BURST), refilled: now }
    }

    fn take(&mut self, now: Instant) -> bool {
        let dt = now.saturating_duration_since(self.refilled).as_secs_f64();
        self.tokens = (self.tokens + dt * f64::from(CALLS_PER_SECOND)).min(f64::from(CALL_BURST));
        self.refilled = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Time that counts for activation windows: monotonic time minus the time a host dialog of the
/// plugin was open.
#[derive(Debug)]
struct DialogClock {
    base: Instant,
    paused: Duration,
    open_since: Option<Instant>,
    open: u32,
}

impl DialogClock {
    fn new(now: Instant) -> DialogClock {
        DialogClock { base: now, paused: Duration::ZERO, open_since: None, open: 0 }
    }

    fn effective(&self, now: Instant) -> Duration {
        let running = self.open_since.map_or(Duration::ZERO, |s| now.saturating_duration_since(s));
        now.saturating_duration_since(self.base).saturating_sub(self.paused + running)
    }

    fn opened(&mut self, now: Instant) {
        if self.open == 0 {
            self.open_since = Some(now);
        }
        self.open += 1;
    }

    fn closed(&mut self, now: Instant) {
        self.open = self.open.saturating_sub(1);
        if self.open == 0 {
            if let Some(s) = self.open_since.take() {
                self.paused += now.saturating_duration_since(s);
            }
        }
    }
}

type Counts = Arc<Mutex<Vec<u32>>>;

#[derive(Debug)]
struct PluginLimits {
    bucket: TokenBucket,
    windows: HashMap<(usize, String), VecDeque<Instant>>,
    runs: HashMap<RunId, Counts>,
    activation: Option<(UserActivation, Duration)>,
    /// When the latest activation that counts for `ui.navigate` was recorded, until a `closeSideMenus` uses it.
    side_menus: Option<Duration>,
    clock: DialogClock,
    last_modal: Option<String>,
    /// The user dismissed its modal or host dialog: no `ui.modal.open`, `ui.confirm` or `ui.details` until its next
    /// user activation (§5.3). Kept across sandbox runs.
    dismissed: bool,
}

impl PluginLimits {
    fn new(now: Instant) -> PluginLimits {
        PluginLimits {
            bucket: TokenBucket::new(now),
            windows: HashMap::new(),
            runs: HashMap::new(),
            activation: None,
            side_menus: None,
            clock: DialogClock::new(now),
            last_modal: None,
            dismissed: false,
        }
    }

    /// The pending activation counts for `method` and is inside its window (dialog time not
    /// counted).
    fn fresh_activation(&self, now: Instant, method: &str, window_ms: u64) -> bool {
        match &self.activation {
            Some((a, at)) => {
                a.as_caps().counts_for(method)
                    && self.clock.effective(now).saturating_sub(*at) <= Duration::from_millis(window_ms)
            }
            None => false,
        }
    }
}

/// A taken in-flight slot; dropping it releases the slot.
#[derive(Debug)]
pub struct InFlightGuard {
    counts: Counts,
    slots: Vec<usize>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut c = self.counts.lock().unwrap_or_else(|p| p.into_inner());
        for &i in &self.slots {
            c[i] = c[i].saturating_sub(1);
        }
    }
}

/// Every plugin's limits.
#[derive(Debug, Default)]
pub struct Limiter {
    plugins: Mutex<HashMap<PluginId, PluginLimits>>,
}

/// How a limit refused a call (the text of the `ERATE` message).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl Limiter {
    fn lock(&self) -> MutexGuard<'_, HashMap<PluginId, PluginLimits>> {
        self.plugins.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn with<T>(&self, plugin: &PluginId, f: impl FnOnce(&mut PluginLimits, Instant) -> T) -> T {
        let now = Instant::now();
        let mut all = self.lock();
        let l = all.entry(plugin.clone()).or_insert_with(|| PluginLimits::new(now));
        f(l, now)
    }

    /// Take one token of the broker's bucket; `false` = over 50/s (burst 200).
    pub fn take_token(&self, plugin: &PluginId) -> bool {
        self.with(plugin, |l, now| l.bucket.take(now))
    }

    /// Check and record the per-method rate windows of `method`. `instance` names the surface
    /// instance for per-instance limits (`ui.refresh`). A refused call is not recorded.
    pub fn check_rates(&self, plugin: &PluginId, method: &str, instance: Option<&str>) -> Result<(), Refused> {
        self.with(plugin, |l, now| {
            let mut keys = Vec::new();
            for (idx, lim) in RATE_LIMITS.iter().enumerate() {
                if !lim.methods.contains(&method) {
                    continue;
                }
                let scope = if lim.shared { "*" } else { method };
                let inst = if lim.per_instance { instance.unwrap_or("") } else { "" };
                keys.push(((idx, format!("{scope}\u{0}{inst}")), lim));
            }
            for (key, lim) in &keys {
                let per = Duration::from_millis(lim.per_ms);
                let w = l.windows.entry(key.clone()).or_default();
                while w.front().is_some_and(|t| now.saturating_duration_since(*t) >= per) {
                    w.pop_front();
                }
                if w.len() >= lim.max as usize {
                    return Err(Refused(describe_rate(method, lim)));
                }
            }
            for (key, _) in keys {
                l.windows.entry(key).or_default().push_back(now);
            }
            if l.windows.len() > MAX_WINDOW_KEYS {
                sweep(&mut l.windows, now);
            }
            Ok(())
        })
    }

    /// Take the in-flight slots of `method` for this run; `Err` when one is full.
    pub fn enter(&self, plugin: &PluginId, run: RunId, method: &str) -> Result<Option<InFlightGuard>, Refused> {
        let slots: Vec<usize> =
            IN_FLIGHT_LIMITS.iter().enumerate().filter(|(_, l)| l.methods.contains(&method)).map(|(i, _)| i).collect();
        if slots.is_empty() {
            return Ok(None);
        }
        let counts = self.with(plugin, |l, _| {
            l.runs.entry(run).or_insert_with(|| Arc::new(Mutex::new(vec![0; IN_FLIGHT_LIMITS.len()]))).clone()
        });
        let mut c = counts.lock().unwrap_or_else(|p| p.into_inner());
        for &i in &slots {
            let lim = &IN_FLIGHT_LIMITS[i];
            if c[i] >= lim.max {
                let what = if lim.methods.len() > 2 { "system.*.set".to_owned() } else { lim.methods.join(" and ") };
                let s = if lim.max == 1 { "" } else { "s" };
                return Err(Refused(format!("at most {} {what} call{s} in flight", lim.max)));
            }
        }
        for &i in &slots {
            c[i] += 1;
        }
        drop(c);
        Ok(Some(InFlightGuard { counts, slots }))
    }

    /// A user action of the plugin (§5.3). One that counts for no gated method (a slider or
    /// `textField` `onChange`, `onIndexChange`) leaves the current activation, and a dismissal, alone.
    pub fn record_activation(&self, plugin: &PluginId, a: UserActivation) {
        if !ACTIVATION_WINDOWS.iter().any(|(m, _)| a.as_caps().counts_for(m)) {
            return;
        }
        self.with(plugin, |l, now| {
            let at = l.clock.effective(now);
            l.side_menus = a.as_caps().counts_for("ui.navigate").then_some(at);
            l.activation = Some((a, at));
            l.dismissed = false;
        });
    }

    /// The user dismissed the plugin's modal or host dialog (§5.3).
    pub fn dismiss(&self, plugin: &PluginId) {
        self.with(plugin, |l, _| l.dismissed = true);
    }

    /// Did the user dismiss the plugin's modal or host dialog since its last user activation?
    pub fn dismissed(&self, plugin: &PluginId) -> bool {
        self.with(plugin, |l, _| l.dismissed)
    }

    /// Consume the plugin's activation for `method` if it counts for it and is at most
    /// `window_ms` old (dialog time excluded).
    pub fn consume_activation(&self, plugin: &PluginId, method: &str, window_ms: u64) -> bool {
        self.with(plugin, |l, now| {
            let fresh = l.fresh_activation(now, method, window_ms);
            if fresh {
                l.activation = None;
            }
            fresh
        })
    }

    /// Is there an activation [`Limiter::consume_activation`] would accept, without consuming
    /// it (§5.3 check order: peeked before the rate limits, consumed after them)?
    pub fn has_activation(&self, plugin: &PluginId, method: &str, window_ms: u64) -> bool {
        self.with(plugin, |l, now| l.fresh_activation(now, method, window_ms))
    }

    /// `ui.navigate {closeSideMenus}` (§5.3): use the latest activation that counts for `ui.navigate` and is at most
    /// `window_ms` old (dialog time excluded), whether a call consumed it or not, once.
    pub fn take_side_menus(&self, plugin: &PluginId, window_ms: u64) -> bool {
        self.with(plugin, |l, now| {
            let t = l.clock.effective(now);
            l.side_menus.take_if(|at| t.saturating_sub(*at) <= Duration::from_millis(window_ms)).is_some()
        })
    }

    /// Drop the plugin's pending activation (a `link.open` press spends itself on its sheet).
    pub fn clear_activation(&self, plugin: &PluginId) {
        self.with(plugin, |l, _| l.activation = None);
    }

    /// A host dialog of the plugin opened (activation windows stop counting).
    pub fn dialog_opened(&self, plugin: &PluginId) {
        self.with(plugin, |l, now| l.clock.opened(now));
    }

    /// A host dialog of the plugin closed.
    pub fn dialog_closed(&self, plugin: &PluginId) {
        self.with(plugin, |l, now| l.clock.closed(now));
    }

    /// Remember the plugin's newest modal id (a dialog may open over it).
    pub fn set_last_modal(&self, plugin: &PluginId, modal: Option<String>) {
        self.with(plugin, |l, _| l.last_modal = modal);
    }

    /// The plugin's newest modal id, if any.
    pub fn last_modal(&self, plugin: &PluginId) -> Option<String> {
        self.with(plugin, |l, _| l.last_modal.clone())
    }

    /// The run ended: drop its in-flight counts and the plugin's activation and modal.
    pub fn run_ended(&self, plugin: &PluginId, run: RunId) {
        let mut all = self.lock();
        if let Some(l) = all.get_mut(plugin) {
            l.runs.remove(&run);
            l.activation = None;
            l.last_modal = None;
        }
    }

    /// The plugin is no longer active (disabled, uninstalled, …): forget its activation, modal
    /// and every run's in-flight counts. The bucket and the rate windows stay.
    pub fn deactivated(&self, plugin: &PluginId) {
        let mut all = self.lock();
        if let Some(l) = all.get_mut(plugin) {
            l.runs.clear();
            l.activation = None;
            l.last_modal = None;
        }
    }
}

fn sweep(windows: &mut HashMap<(usize, String), VecDeque<Instant>>, now: Instant) {
    windows.retain(|(idx, _), w| {
        let per = Duration::from_millis(RATE_LIMITS[*idx].per_ms);
        while w.front().is_some_and(|t| now.saturating_duration_since(*t) >= per) {
            w.pop_front();
        }
        !w.is_empty()
    });
}

fn describe_rate(method: &str, l: &caps::RateLimit) -> String {
    let what = if l.shared { l.methods.join(" and ") } else { method.to_owned() };
    let s = if l.max == 1 { "" } else { "s" };
    let per = match l.per_ms {
        1000 => "second".to_owned(),
        ms if ms > 1000 => format!("{} s", ms as f64 / 1000.0),
        ms => format!("{ms} ms"),
    };
    let inst = if l.per_instance { " per surface instance" } else { "" };
    format!("{what} allows {} call{s} per {per}{inst}", l.max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pid() -> PluginId {
        "io.example.limits.test".parse().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn bucket_allows_a_burst_of_200_then_50_per_second() {
        let l = Limiter::default();
        let p = pid();
        for _ in 0..200 {
            assert!(l.take_token(&p));
        }
        assert!(!l.take_token(&p), "burst exhausted");
        tokio::time::advance(Duration::from_millis(100)).await;
        let mut n = 0;
        while l.take_token(&p) {
            n += 1;
        }
        assert_eq!(n, 5, "50/s refill");
        tokio::time::advance(Duration::from_secs(60)).await;
        let mut n = 0;
        while l.take_token(&p) {
            n += 1;
        }
        assert_eq!(n, 200, "refill caps at the burst");
    }

    #[tokio::test(start_paused = true)]
    async fn toast_windows_are_1_per_second_and_10_per_minute() {
        let l = Limiter::default();
        let p = pid();
        assert!(l.check_rates(&p, "toasts.show", None).is_ok());
        let e = l.check_rates(&p, "toasts.show", None).unwrap_err();
        assert!(e.0.contains("per second"), "{e:?}");
        for _ in 0..9 {
            tokio::time::advance(Duration::from_millis(1000)).await;
            assert!(l.check_rates(&p, "toasts.show", None).is_ok());
        }
        tokio::time::advance(Duration::from_millis(1000)).await;
        let e = l.check_rates(&p, "toasts.show", None).unwrap_err();
        assert!(e.0.contains("10 calls per 60 s"), "{e:?}");
        tokio::time::advance(Duration::from_secs(51)).await;
        assert!(l.check_rates(&p, "toasts.show", None).is_ok());
        // Methods without limits are never refused.
        for _ in 0..1000 {
            assert!(l.check_rates(&p, "storage.get", None).is_ok());
        }
    }

    #[tokio::test(start_paused = true)]
    async fn shim_budget_is_shared_and_refresh_is_per_instance() {
        let l = Limiter::default();
        let p = pid();
        for i in 0..10 {
            let m = if i % 2 == 0 { "steam.call" } else { "steam.store.get" };
            assert!(l.check_rates(&p, m, None).is_ok());
        }
        assert!(l.check_rates(&p, "steam.store.get", None).is_err());
        for _ in 0..4 {
            assert!(l.check_rates(&p, "ui.refresh", Some("panel/main/1")).is_ok());
        }
        assert!(l.check_rates(&p, "ui.refresh", Some("panel/main/1")).is_err());
        assert!(l.check_rates(&p, "ui.refresh", Some("panel/main/2")).is_ok(), "another instance");
        // Plugin-chosen instance keys do not grow without bound.
        for i in 0..2000 {
            tokio::time::advance(Duration::from_millis(1)).await;
            let _ = l.check_rates(&p, "ui.refresh", Some(&format!("panel/x/{i}")));
        }
        tokio::time::advance(Duration::from_secs(2)).await;
        let _ = l.check_rates(&p, "ui.refresh", Some("panel/y/0"));
        let n = l.lock().get(&p).unwrap().windows.len();
        assert!(n <= MAX_WINDOW_KEYS + 1, "{n} window keys");
    }

    #[tokio::test]
    async fn in_flight_is_per_run_and_released_on_drop() {
        let l = Limiter::default();
        let p = pid();
        let mut guards = Vec::new();
        for _ in 0..8 {
            guards.push(l.enter(&p, RunId(1), "net.fetch").unwrap().unwrap());
        }
        let e = l.enter(&p, RunId(1), "net.fetch").unwrap_err();
        assert_eq!(e.0, "at most 8 net.fetch calls in flight");
        guards.pop();
        assert!(l.enter(&p, RunId(1), "net.fetch").unwrap().is_some());
        // A new run does not inherit the old run's calls.
        l.run_ended(&p, RunId(1));
        assert!(l.enter(&p, RunId(2), "net.fetch").unwrap().is_some());
        drop(guards);
        assert!(l.enter(&p, RunId(2), "storage.get").unwrap().is_none(), "no limit, no guard");
        let _one = l.enter(&p, RunId(2), "system.tdp.set").unwrap().unwrap();
        let e = l.enter(&p, RunId(2), "system.fan.set").unwrap_err();
        assert_eq!(e.0, "at most 1 system.*.set call in flight");
    }

    #[tokio::test(start_paused = true)]
    async fn activations_are_consumed_once_and_expire_without_dialog_time() {
        let l = Limiter::default();
        let p = pid();
        let click = UserActivation::UiEvent { node_type: "button".into(), prop: "onClick".into() };
        assert!(!l.consume_activation(&p, "clipboard.write", 2000), "none recorded");
        l.record_activation(&p, click.clone());
        assert!(l.consume_activation(&p, "clipboard.write", 2000));
        assert!(!l.consume_activation(&p, "ui.openUrl", 2000), "one activation, one call");

        l.record_activation(&p, click.clone());
        tokio::time::advance(Duration::from_millis(2001)).await;
        assert!(!l.consume_activation(&p, "clipboard.write", 2000), "too old");

        // Time under a host dialog does not count.
        l.record_activation(&p, click.clone());
        tokio::time::advance(Duration::from_millis(1500)).await;
        l.dialog_opened(&p);
        tokio::time::advance(Duration::from_secs(30)).await;
        l.dialog_closed(&p);
        tokio::time::advance(Duration::from_millis(400)).await;
        assert!(l.consume_activation(&p, "ui.openUrl", 2000));

        // A slider move neither counts nor replaces a click.
        l.record_activation(&p, click.clone());
        l.record_activation(&p, UserActivation::UiEvent { node_type: "slider".into(), prop: "onChange".into() });
        assert!(l.consume_activation(&p, "clipboard.write", 2000));

        // A command counts for steam.apps.launch only and is kept for it.
        l.record_activation(&p, UserActivation::CommandOrMenu);
        assert!(!l.consume_activation(&p, "clipboard.write", 2000));
        assert!(l.consume_activation(&p, "steam.apps.launch", 5000));

        l.record_activation(&p, UserActivation::LinkOpen);
        l.run_ended(&p, RunId(1));
        assert!(!l.consume_activation(&p, "ui.openUrl", 2000), "dropped with the run");
    }
}
