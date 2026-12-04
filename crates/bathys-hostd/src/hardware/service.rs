// SPDX-License-Identifier: GPL-2.0-or-later
//! [`HostHardware`]: M5's [`Hardware`] implementation, its shared core ([`Core`]), start and
//! shutdown, the event loops, lease ends and rule application.
//!
//! Concurrency: [`Core::st`] is a `std::sync::Mutex` held only for short sections (never across
//! an `.await`); writes to one knob are serialised by that knob's `tokio` mutex
//! ([`Core::knob_lock`]); rule application is serialised by [`Core::rules_lock`], which takes
//! knob locks one at a time. A knob lock is never held while waiting for a host dialog.
//!
//! Event sources (all stop at shutdown):
//! - the host bus: app started/stopped and the running set (rules), host UI shown (looks),
//!   plugin set changes (a lost permission ends a lease), deactivation;
//! - `power_supply`, polled: `battery.changed`, `power.ac`, the debounced AC state and the
//!   `batteryBelow` crossings of the rules;
//! - logind `PrepareForSleep`: `session.suspend`, `session.resume`, rules +3 s after resume;
//! - the Hw1 provider's `Changed` signal (the fake's change notices with in-memory backends);
//! - steamos-manager and power-profiles-daemon `PropertiesChanged` (the fakes are polled), from
//!   which hostd notices another writer (overridden) and reports `changed`;
//! - `NameOwnerChanged` of the backend names: re-resolve, `available`/`unavailable`, health.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::StreamExt;
use serde_json::Value;

use bathys_proto::api::{HardwareHealth, HardwareStateResult};
use bathys_proto::consent::ConsentLine;
use bathys_proto::hardware::{ChangeReason, Knob};
use bathys_proto::rpc::broker::{ActiveRule, PowerConflict, ReadBack, RuleFailure};
use bathys_proto::rpc::HostEvent;
use bathys_system::hw1::Change;
use bathys_system::logind::SleepEvent;
use bathys_system::steamos_manager::HwInterface;

use super::backends::{Backends, Kind, Revocations};
use super::knobs::{Route, Snapshot};
use super::leases::Leases;
use super::methods::Write;
use super::rules::{self, AppTracker, BatteryTracker, RuleContext};
use super::store::{self, HardwareFile};
use super::sysfs::{self, IdleSample, PowerSupply};
use super::{confirm, report, Hardware, HardwareConfig};
use crate::ctx::HostCtx;
use crate::events::{Event, Received};
use crate::types::{rpc_err, CallCtx, DeactivateReason, ErrorCode, Permission, PluginCtx, PluginId, RpcResult};
use crate::Component;

/// The active look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveLook {
    /// Whose.
    pub plugin: PluginId,
    /// Its contribution id.
    pub id: String,
    /// The re-serialised copy.
    pub path: PathBuf,
}

/// Look state (§5.3 `display.look.set`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LookState {
    /// The look plugins asked for.
    pub active: Option<ActiveLook>,
    /// Host UI is shown: the look is suspended.
    pub host_ui: bool,
    /// gamescope has it now.
    pub applied: bool,
}

/// Mutable state (held briefly).
#[derive(Debug, Default)]
pub struct State {
    /// Leases.
    pub leases: Leases,
    /// `hardware.json`.
    pub file: HardwareFile,
    /// Knobs hostd saw another writer change since the holder's write (non-provider knobs;
    /// the provider reports its own).
    pub overridden: BTreeSet<Knob>,
    /// The last read-back per knob.
    pub read_back: BTreeMap<Knob, ReadBack>,
    /// The value a plugin last wrote per knob (override detection).
    pub last_written: BTreeMap<Knob, (PluginId, Value)>,
    /// The last observed value per knob.
    pub last_seen: BTreeMap<Knob, Value>,
    /// Until when change notices for a knob are echoes of hostd's own write.
    pub own_until: BTreeMap<Knob, tokio::time::Instant>,
    /// `system.profiles.get.active` per plugin.
    pub active: BTreeMap<PluginId, ActiveRule>,
    /// Running apps.
    pub apps: AppTracker,
    /// `batteryBelow` hysteresis.
    pub battery: BatteryTracker,
    /// The last power reading.
    pub power: Option<PowerSupply>,
    /// The AC state rules use (debounced).
    pub rules_ac: bool,
    /// Looks.
    pub look: LookState,
    /// GPU idle samples per plugin (`system.sensors.read`).
    pub idle: BTreeMap<PluginId, IdleSample>,
    /// The consent envelope (refreshed with the backends, [`report::envelope`]).
    pub envelope: BTreeMap<Permission, Vec<ConsentLine>>,
    /// Availability per knob (for `available` / `unavailable`).
    pub availability: BTreeMap<Knob, bool>,
    /// power-profiles-daemon refused a hold ([`bathys_system::Error::NotAuthorized`], polkit)
    /// since the last hold that worked.
    pub ppd_unauthorized: bool,
    /// The conflict table as last detected.
    pub conflicts: Vec<PowerConflict>,
}

/// Why a lease ends (logged only).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaseEnd {
    /// `system.hardware.release`.
    Plugin,
    /// The user's Release in Home.
    User,
    /// The plugin was deactivated or lost the permission.
    Deactivated,
    /// The lease moved to another plugin.
    Moved,
    /// `system.profiles.clear` or new rules without the knob.
    Rules,
    /// hostd shuts down.
    Shutdown,
}

/// Shared by the service, its tasks and the method handlers.
pub struct Core {
    /// The host context.
    pub ctx: HostCtx,
    /// Configuration.
    pub cfg: HardwareConfig,
    be: RwLock<Arc<Backends>>,
    st: Mutex<State>,
    knob_locks: BTreeMap<Knob, tokio::sync::Mutex<()>>,
    /// Rule application, one at a time.
    pub rules_lock: tokio::sync::Mutex<()>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
    /// Provider revocations.
    pub revocations: Revocations,
    ac_generation: AtomicU64,
}

impl std::fmt::Debug for Core {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("hardware::Core").finish_non_exhaustive()
    }
}

/// How long change notices after hostd's own write count as its echo.
const OWN_ECHO: Duration = Duration::from_secs(2);

impl Core {
    fn new(ctx: HostCtx, cfg: HardwareConfig) -> Core {
        Core {
            ctx,
            cfg,
            be: RwLock::new(Arc::new(Backends::absent())),
            st: Mutex::new(State::default()),
            knob_locks: Knob::ALL.into_iter().map(|k| (k, tokio::sync::Mutex::new(()))).collect(),
            rules_lock: tokio::sync::Mutex::new(()),
            tasks: Mutex::new(Vec::new()),
            revocations: Revocations::default(),
            ac_generation: AtomicU64::new(0),
        }
    }

    /// The connected backends.
    pub fn be(&self) -> Arc<Backends> {
        self.be.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// The state (short sections only).
    pub fn st(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The write lock of `knob`.
    pub fn knob_lock(&self, knob: Knob) -> &tokio::sync::Mutex<()> {
        &self.knob_locks[&knob]
    }

    /// Probe every backend.
    pub async fn snapshot(&self) -> Snapshot {
        Snapshot::take(&self.be(), &self.revocations, &self.cfg.fs_root).await
    }

    /// Safe mode: no hardware writes (§4).
    pub fn safe(&self) -> bool {
        self.ctx.safe_mode().on()
    }

    /// `EPERM` in safe mode.
    pub fn no_writes_in_safe_mode(&self) -> RpcResult<()> {
        if self.safe() {
            return Err(rpc_err(ErrorCode::Eperm, "safe mode: Bathysphere makes no hardware writes"));
        }
        Ok(())
    }

    /// A plugin's display name (its id when it is not installed).
    pub fn plugin_name(&self, id: &PluginId) -> String {
        self.ctx.svc().registry.get(id).map(|r| r.ctx.name().to_owned()).unwrap_or_else(|| id.to_string())
    }

    /// Notify a knob change: the `hardware.changed` push (M4) and the plugin event (M1).
    pub fn changed(&self, knob: Knob, reason: ChangeReason) {
        self.ctx.emit(Event::HardwareStateChanged { knob });
        self.ctx.emit(Event::Plugin(HostEvent::HardwareChanged { knob, reason }));
    }

    /// Mark `knob`'s next change notices as hostd's own echo.
    pub fn own_write(&self, knob: Knob) {
        self.st().own_until.insert(knob, tokio::time::Instant::now() + OWN_ECHO);
    }

    fn is_own_echo(&self, knob: Knob) -> bool {
        self.st().own_until.get(&knob).is_some_and(|t| tokio::time::Instant::now() < *t)
    }

    /// Persist `hardware.json` from the state.
    pub fn save_file(&self) -> RpcResult<()> {
        let f = self.st().file.clone();
        store::save(&self.ctx.paths().hardware_file(), &f)
            .map_err(|e| rpc_err(ErrorCode::Einternal, format!("cannot write hardware.json: {e}")))
    }

    /// The plugin's context when its rules may apply: installed, enabled, not revoked, holding
    /// `system.profiles`.
    pub fn rules_eligible(&self, id: &PluginId) -> Option<Arc<PluginCtx>> {
        let r = self.ctx.svc().registry.get(id)?;
        (r.enabled && r.revoked.is_none() && r.ctx.has(Permission::SystemProfiles)).then_some(r.ctx)
    }

    // --- lease ends ------------------------------------------------------------------------

    /// End `knob`'s lease (whoever holds it) and restore the knob (§4). Returns the former holder.
    pub async fn end_lease(&self, knob: Knob, why: LeaseEnd) -> Option<PluginId> {
        let _w = self.knob_lock(knob).lock().await;
        let lease = self.st().leases.end(knob)?;
        tracing::info!(knob = knob.as_str(), plugin = %lease.plugin, ?why, "hardware lease ended");
        self.restore_default(knob, &lease.plugin).await;
        {
            let mut st = self.st();
            st.last_written.remove(&knob);
            st.overridden.remove(&knob);
        }
        self.changed(knob, ChangeReason::LeaseEnded);
        Some(lease.plugin)
    }

    /// End every lease of `plugin`.
    pub async fn end_plugin_leases(&self, plugin: &PluginId, why: LeaseEnd) {
        let held = self.st().leases.of(plugin);
        for k in held {
            self.end_lease(k, why).await;
        }
    }

    /// Ask the backend to restore `knob` after `plugin`'s use (the caller holds the knob lock):
    /// the provider's `Release`, power-profiles-daemon `ReleaseProfile`, or the recorded value of
    /// `governor` and a steamos-manager fan, written only while the knob still holds the
    /// plugin's last value. Failures are logged: restoring is best effort and never retried.
    pub async fn restore_default(&self, knob: Knob, plugin: &PluginId) {
        let be = self.be();
        let snap = self.snapshot().await;
        let route = snap.resolve(knob).route;
        let r = match route {
            Some(Route::Hw1) => {
                self.own_write(knob);
                be.hw1.release(&[knob.as_str().to_owned()]).await
            }
            Some(Route::Energy(_)) => be.energy.release(plugin.as_str()).await,
            Some(Route::Som(iface @ (HwInterface::CpuScaling1 | HwInterface::FanControl1))) => {
                self.restore_recorded(knob, iface).await
            }
            _ => Ok(()),
        };
        if let Err(e) = r {
            tracing::warn!(knob = knob.as_str(), code = e.code(), "restoring a knob failed");
        }
    }

    async fn restore_recorded(&self, knob: Knob, iface: HwInterface) -> bathys_system::Result<()> {
        let Some(rec) = self.st().file.restore.get(&knob).cloned() else { return Ok(()) };
        let be = self.be();
        let current = match iface {
            HwInterface::CpuScaling1 => be.som.governor().await?.governor,
            _ => be.som.fan().await?.mode,
        };
        if current == rec.last {
            self.own_write(knob);
            match iface {
                HwInterface::CpuScaling1 => be.som.set_governor(&rec.before).await?,
                _ => be.som.set_fan(&rec.before).await?,
            }
        } else {
            tracing::info!(knob = knob.as_str(), "another writer changed the knob; not restoring it");
        }
        self.st().file.restore.remove(&knob);
        if let Err(e) = self.save_file() {
            tracing::error!(error = %e.message, "cannot persist hardware.json");
        }
        Ok(())
    }

    /// At start: restore every recorded knob of an earlier run (its leases ended with it).
    async fn restore_previous_run(&self) {
        let knobs: Vec<Knob> = self.st().file.restore.keys().copied().collect();
        for k in knobs {
            let iface = if k == Knob::Governor { HwInterface::CpuScaling1 } else { HwInterface::FanControl1 };
            let _w = self.knob_lock(k).lock().await;
            if let Err(e) = self.restore_recorded(k, iface).await {
                tracing::warn!(knob = k.as_str(), code = e.code(), "cannot restore a knob of the previous run yet");
            }
        }
    }

    // --- rules -------------------------------------------------------------------------------

    /// The rules' context now.
    pub fn rule_context(&self) -> RuleContext {
        let st = self.st();
        RuleContext { app: st.apps.current(), on_ac: st.rules_ac, below: st.battery.below() }
    }

    /// Apply every eligible plugin's rules (§11.8). Never in safe mode. `trigger` is logged.
    pub async fn apply_rules(&self, trigger: &'static str) {
        if self.safe() {
            return;
        }
        let _g = self.rules_lock.lock().await;
        let all: Vec<(PluginId, Vec<bathys_proto::rpc::broker::HardwareRule>)> =
            self.st().file.rules.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        if all.is_empty() {
            return;
        }
        let ctx = self.rule_context();
        tracing::debug!(trigger, "applying hardware rules");
        for (plugin, rules) in all {
            let Some(pctx) = self.rules_eligible(&plugin) else { continue };
            let winner = rules::winner(&rules, &ctx);
            let knobs: BTreeSet<Knob> = rules.iter().flat_map(|r| r.set.knobs()).collect();
            let mut failed = Vec::new();
            for k in knobs {
                if let Err(e) = self.apply_rule_knob(&pctx, k, winner).await {
                    failed.push(RuleFailure { knob: k, code: e.code, message: e.message });
                }
            }
            self.st().active.insert(plugin.clone(), ActiveRule { rule: winner.map(|r| r.id.clone()), failed });
        }
    }

    async fn apply_rule_knob(
        &self,
        plugin: &Arc<PluginCtx>,
        k: Knob,
        winner: Option<&bathys_proto::rpc::broker::HardwareRule>,
    ) -> RpcResult<()> {
        if !plugin.has(k.permission()) {
            return Err(rpc_err(ErrorCode::Eperm, format!("`{}` is not granted", k.permission().as_str())));
        }
        {
            let mut st = self.st();
            match st.leases.check(k, &plugin.id) {
                Err(holder) => {
                    drop(st);
                    return Err(rpc_err(ErrorCode::Ebusy, format!("`{k}` is leased by {}", self.plugin_name(&holder))));
                }
                Ok(()) => {
                    if st.leases.holder(k).is_none() {
                        st.leases.take(k, &plugin.id, true);
                    }
                }
            }
        }
        if self.is_overridden(k).await {
            return Ok(());
        }
        let target = winner.and_then(|r| Write::from_rule(&r.set, k).transpose()).transpose()?;
        match target {
            Some(w) => self.write_from_rule(plugin, &w).await,
            None => {
                let _wl = self.knob_lock(k).lock().await;
                if self.st().last_written.get(&k).is_some_and(|(p, _)| p == &plugin.id) {
                    self.restore_default(k, &plugin.id).await;
                    self.st().last_written.remove(&k);
                    self.changed(k, ChangeReason::Rule);
                }
                Ok(())
            }
        }
    }

    /// Is `knob` marked overridden (by the provider, or by hostd's observation)?
    pub async fn is_overridden(&self, knob: Knob) -> bool {
        if self.st().overridden.contains(&knob) {
            return true;
        }
        if super::knobs::is_hw1_knob(knob) {
            let be = self.be();
            if let Ok(d) = be.hw1.describe(knob.as_str()).await {
                return d.overridden;
            }
        }
        false
    }

    // --- observation -------------------------------------------------------------------------

    /// Read `knob` and compare with the last observation: another writer since the holder's write
    /// marks it overridden, and any difference is reported as `changed` (hostd's own writes set
    /// the baseline when they read back, so they are not reported twice).
    pub async fn observe(&self, knob: Knob) {
        // A write of this knob in flight sets the baseline itself when it reads back.
        let Ok(_w) = self.knob_lock(knob).try_lock() else { return };
        if knob == Knob::Fan && !self.be().som.probe().await.is_ok_and(|p| p.fan.is_some()) {
            return; // the provider's fan reports through `Changed`
        }
        let Ok(v) = self.current_value(knob).await else { return };
        let report = {
            let mut st = self.st();
            let prev = st.last_seen.insert(knob, v.clone());
            let differs = prev.as_ref().is_some_and(|p| *p != v);
            if differs && st.last_written.get(&knob).is_some_and(|(_, w)| *w != v) {
                st.overridden.insert(knob);
            }
            differs
        };
        if report {
            self.changed(knob, ChangeReason::Changed);
        }
    }

    fn hw1_change(&self, c: &Change) {
        let Some(knob) = Knob::from_name(&c.knob) else { return };
        let reason = match c.reason.as_str() {
            "released" => ChangeReason::LeaseEnded,
            "reasserted-ac" => ChangeReason::ReassertedAc,
            "reasserted-resume" => ChangeReason::ReassertedResume,
            "overridden" => ChangeReason::Overridden,
            "reverted-temperature" => ChangeReason::RevertedTemperature,
            "reverted-sensor" => ChangeReason::RevertedSensor,
            "reverted-sleep" => ChangeReason::RevertedSleep,
            "reverted-disconnect" => ChangeReason::RevertedDisconnect,
            "reverted-stop" => ChangeReason::RevertedStop,
            "capped-battery" => ChangeReason::CappedBattery,
            "raised-with-sustained" => ChangeReason::RaisedWithSustained,
            "available" => ChangeReason::Available,
            "unavailable" => ChangeReason::Unavailable,
            _ => ChangeReason::Changed,
        };
        if matches!(reason, ChangeReason::Changed | ChangeReason::LeaseEnded) && self.is_own_echo(knob) {
            return;
        }
        if matches!(reason, ChangeReason::RevertedTemperature | ChangeReason::RevertedSensor)
            && matches!(knob, Knob::Fan | Knob::ChargeBehaviour)
        {
            let holder = self.st().leases.holder(knob).cloned();
            if let Some(h) = holder {
                tracing::warn!(knob = knob.as_str(), plugin = %h, "provider safety revert: the hardware confirm is withdrawn");
                if let Err(e) = confirm::withdraw(&self.ctx, &h, Some(knob)) {
                    tracing::error!(error = %e.message, "cannot withdraw a hardware confirm");
                }
            }
        }
        if matches!(reason, ChangeReason::Available | ChangeReason::Unavailable) {
            self.st().availability.insert(knob, reason == ChangeReason::Available);
            self.ctx.emit(Event::HealthChanged);
        }
        self.changed(knob, reason);
    }

    /// Re-resolve every knob: `available` / `unavailable` for differences, a fresh consent
    /// envelope and conflict table, and `health.changed` when anything moved.
    pub async fn refresh(&self, emit: bool) {
        let snap = self.snapshot().await;
        let now: BTreeMap<Knob, bool> = Knob::ALL.into_iter().map(|k| (k, snap.resolve(k).route.is_some())).collect();
        let envelope = report::envelope(self, &snap).await;
        let conflicts = self.detect_conflicts(&snap).await;
        let diffs: Vec<(Knob, bool)> = {
            let mut st = self.st();
            let diffs = if st.availability.is_empty() {
                Vec::new()
            } else {
                now.iter().filter(|(k, v)| st.availability.get(k) != Some(v)).map(|(k, v)| (*k, *v)).collect()
            };
            let health = diffs.len() + usize::from(st.conflicts != conflicts) + usize::from(st.envelope != envelope);
            st.availability = now;
            st.envelope = envelope;
            st.conflicts = conflicts;
            for (k, on) in &diffs {
                if !on {
                    st.last_seen.remove(k);
                }
            }
            if health > 0 && emit {
                self.ctx.emit(Event::HealthChanged);
            }
            diffs
        };
        if diffs.iter().any(|(_, on)| *on) {
            self.baseline().await;
        }
        if emit {
            for (k, on) in diffs {
                self.changed(k, if on { ChangeReason::Available } else { ChangeReason::Unavailable });
            }
        }
    }

    /// Record the current value of every knob hostd observes that has no baseline yet, so
    /// that the first change another writer makes after start (or after a backend returns) is
    /// reported.
    async fn baseline(&self) {
        for k in OBSERVED {
            if self.st().last_seen.contains_key(&k) {
                continue;
            }
            if let Ok(v) = self.current_value(k).await {
                self.st().last_seen.entry(k).or_insert(v);
            }
        }
    }

    /// The conflict table now.
    pub async fn detect_conflicts(&self, snap: &Snapshot) -> Vec<PowerConflict> {
        let be = self.be();
        let mut owned = BTreeSet::new();
        if let Some(sys) = &be.system {
            if let Ok(dbus) = zbus::fdo::DBusProxy::new(sys).await {
                for n in super::conflicts::bus_names() {
                    if let Ok(name) = zbus::names::BusName::try_from(n) {
                        if matches!(
                            tokio::time::timeout(Duration::from_secs(2), dbus.name_has_owner(name)).await,
                            Ok(Ok(true))
                        ) {
                            owned.insert(n.to_owned());
                        }
                    }
                }
            }
        }
        let root = self.cfg.fs_root.clone();
        let home = self.cfg.home.clone();
        let remotes = snap.som.as_ref().map(|p| p.remotes.clone()).unwrap_or_default();
        tokio::task::spawn_blocking(move || {
            super::conflicts::detect(&super::conflicts::Inputs {
                root: &root,
                home: home.as_deref(),
                owned: &owned,
                remotes: &remotes,
            })
        })
        .await
        .unwrap_or_default()
    }

    // --- power, sleep and the bus ------------------------------------------------------------

    async fn power_tick(self: &Arc<Self>) {
        let root = self.cfg.fs_root.clone();
        let Ok(ps) = tokio::task::spawn_blocking(move || sysfs::power_supply(&root)).await else { return };
        let thresholds = rules::thresholds(self.st().file.rules.values().flatten());
        let (battery_event, ac_event, crossed, first) = {
            let mut st = self.st();
            let prev = st.power.replace(ps.clone());
            let first = prev.is_none();
            let info = ps.battery_info();
            // Only changes after the first reading (the first is the baseline).
            let battery_event = match (&prev, info) {
                (Some(p), Some(now)) if p.battery_info() != Some(now) => Some(now),
                _ => None,
            };
            let ac_event = match &prev {
                Some(p) if ps.has_adapter && p.ac() != ps.ac() => Some(ps.ac()),
                _ => None,
            };
            if first {
                st.rules_ac = ps.ac();
            }
            let crossed = st.battery.update(ps.battery.as_ref().map(|b| b.percent), &thresholds);
            (battery_event, ac_event, crossed, first)
        };
        if let Some(b) = battery_event {
            self.ctx.emit(Event::Plugin(HostEvent::BatteryChanged {
                percent: b.percent,
                charging: b.charging,
                ac: b.ac,
            }));
        }
        if let Some(online) = ac_event {
            self.ctx.emit(Event::Plugin(HostEvent::PowerAc { online }));
            let generation = self.ac_generation.fetch_add(1, Ordering::SeqCst) + 1;
            let me = self.clone();
            let debounce = self.cfg.timing.ac_debounce;
            self.spawn(async move {
                tokio::time::sleep(debounce).await;
                if me.ac_generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                let changed = {
                    let mut st = me.st();
                    let ac = st.power.as_ref().map(PowerSupply::ac).unwrap_or(true);
                    let changed = st.rules_ac != ac;
                    st.rules_ac = ac;
                    changed
                };
                if changed {
                    me.apply_rules("power.ac").await;
                }
            });
        }
        if crossed && !first {
            self.apply_rules("batteryBelow").await;
        }
    }

    fn spawn(&self, fut: impl std::future::Future<Output = ()> + Send + 'static) {
        let h = tokio::spawn(fut);
        let mut t = self.tasks.lock().unwrap_or_else(|p| p.into_inner());
        t.retain(|h| !h.is_finished());
        t.push(h);
    }

    async fn on_sleep(self: &Arc<Self>, e: SleepEvent) {
        match e {
            SleepEvent::Suspending => self.ctx.emit(Event::Plugin(HostEvent::SessionSuspend)),
            SleepEvent::Resumed => {
                self.ctx.emit(Event::Plugin(HostEvent::SessionResume));
                let me = self.clone();
                let delay = self.cfg.timing.resume_delay;
                self.spawn(async move {
                    tokio::time::sleep(delay).await;
                    me.apply_rules("resume").await;
                });
            }
        }
    }

    async fn on_bus(self: &Arc<Self>, e: Event) {
        match e {
            Event::Plugin(HostEvent::AppStarted { appid }) => {
                let changed = {
                    let mut st = self.st();
                    let before = st.apps.current();
                    st.apps.started(appid);
                    before != st.apps.current()
                };
                if changed {
                    self.apply_rules("app.started").await;
                }
            }
            Event::Plugin(HostEvent::AppStopped { appid }) => {
                let changed = {
                    let mut st = self.st();
                    let before = st.apps.current();
                    st.apps.stopped(appid);
                    before != st.apps.current()
                };
                if changed {
                    self.apply_rules("app.stopped").await;
                }
            }
            Event::RunningApps { appids } => {
                let changed = {
                    let mut st = self.st();
                    let before = st.apps.current();
                    st.apps.running(&appids);
                    before != st.apps.current()
                };
                if changed {
                    self.apply_rules("app").await;
                }
            }
            Event::HostUiShown { shown } => self.host_ui(shown).await,
            Event::PluginsChanged => self.check_permissions().await,
            Event::PluginDeactivated { plugin, reason } => self.deactivated(&plugin, reason).await,
            _ => {}
        }
    }

    /// A lease ends when its holder lost the knob's permission, was uninstalled or disabled.
    async fn check_permissions(&self) {
        let leases = self.st().leases.all();
        for (k, l) in leases {
            let keep = self
                .ctx
                .svc()
                .registry
                .get(&l.plugin)
                .is_some_and(|r| r.enabled && r.revoked.is_none() && r.ctx.has(k.permission()));
            if !keep {
                self.end_lease(k, LeaseEnd::Deactivated).await;
            }
        }
    }

    /// Everything that follows a deactivation (idempotent).
    pub async fn deactivated(&self, plugin: &PluginId, reason: DeactivateReason) {
        self.end_plugin_leases(plugin, LeaseEnd::Deactivated).await;
        self.clear_look_of(plugin).await;
        let mut st = self.st();
        st.active.remove(plugin);
        st.idle.remove(plugin);
        if reason == DeactivateReason::Uninstalled && st.file.rules.remove(plugin).is_some() {
            drop(st);
            if let Err(e) = self.save_file() {
                tracing::error!(error = %e.message, "cannot persist hardware.json");
            }
        }
    }

    // --- looks ---------------------------------------------------------------------------------

    async fn host_ui(&self, shown: bool) {
        let (active, applied) = {
            let mut st = self.st();
            st.look.host_ui = shown;
            (st.look.active.clone(), st.look.applied)
        };
        let Some(active) = active else { return };
        let be = self.be();
        let Ok(control) = be.looks.control(&self.ctx.gamescope_env()) else { return };
        if shown && applied {
            if control.clear().await.is_ok() {
                self.st().look.applied = false;
            }
        } else if !shown && !applied {
            match control.apply(&super::looks::look_for(&active.path)).await {
                Ok(_) => self.st().look.applied = true,
                Err(e) => tracing::warn!(code = e.code(), "cannot restore the active look"),
            }
        }
    }

    /// Clear `plugin`'s look if it is the active one.
    pub async fn clear_look_of(&self, plugin: &PluginId) {
        let was = {
            let mut st = self.st();
            match &st.look.active {
                Some(a) if &a.plugin == plugin => {
                    let applied = st.look.applied;
                    let a = st.look.active.take();
                    st.look.applied = false;
                    a.map(|a| (a, applied))
                }
                _ => None,
            }
        };
        if let Some((a, applied)) = was {
            if applied {
                let be = self.be();
                if let Ok(c) = be.looks.control(&self.ctx.gamescope_env()) {
                    if let Err(e) = c.clear().await {
                        tracing::warn!(code = e.code(), "cannot clear a look");
                    }
                }
            }
            let _ = std::fs::remove_file(&a.path);
        }
    }

    /// The `looks/` directory for re-serialised LUTs.
    pub fn looks_dir(&self) -> PathBuf {
        self.ctx.paths().runtime_dir.join("looks")
    }

    // --- tasks -------------------------------------------------------------------------------

    /// Start the watchers. The D-Bus signal subscriptions are in place when this returns, so
    /// a change a backend signals right after hostd's start is not missed.
    async fn start_tasks(self: &Arc<Self>) {
        let be = self.be();
        // The host bus.
        let me = self.clone();
        let mut sub = self.ctx.subscribe("hardware");
        self.spawn(async move {
            while let Some(r) = sub.recv().await {
                match r {
                    Received::Event(e) => me.on_bus(e).await,
                    Received::Lagged { .. } => {
                        let running = me.ctx.svc().steam.running_apps();
                        me.st().apps.running(&running);
                        me.check_permissions().await;
                    }
                }
            }
        });
        // Power supplies.
        let me = self.clone();
        self.spawn(async move {
            let mut tick = tokio::time::interval(me.cfg.timing.power_poll);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                me.power_tick().await;
            }
        });
        // Periodic refresh (consent envelope, availability, conflicts).
        let me = self.clone();
        self.spawn(async move {
            let mut tick = tokio::time::interval(me.cfg.timing.refresh);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            loop {
                tick.tick().await;
                me.refresh(true).await;
            }
        });
        match be.kind {
            Kind::Fake => self.start_fake_watchers(&be),
            Kind::Bus => self.start_bus_watchers(&be).await,
            Kind::Absent => {}
        }
    }

    fn start_fake_watchers(self: &Arc<Self>, be: &Backends) {
        if let Some(sleep) = &be.fake_sleep {
            let mut rx = sleep.subscribe();
            let me = self.clone();
            self.spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(e) => me.on_sleep(e).await,
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => return,
                    }
                }
            });
        }
        let fake_hw1 = be.fake_hw1.clone();
        let me = self.clone();
        self.spawn(async move {
            let mut tick = tokio::time::interval(me.cfg.timing.fake_poll);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                if let Some(h) = &fake_hw1 {
                    for c in h.take_changes() {
                        me.hw1_change(&c);
                    }
                }
                for k in OBSERVED {
                    me.observe(k).await;
                }
            }
        });
    }

    async fn start_bus_watchers(self: &Arc<Self>, be: &Backends) {
        if let Some(l) = be.logind.clone() {
            match l.sleep_events().await {
                Ok(mut s) => {
                    let me = self.clone();
                    self.spawn(async move {
                        while let Some(e) = s.next().await {
                            me.on_sleep(e).await;
                        }
                    });
                }
                Err(_) => tracing::warn!("cannot subscribe to logind's PrepareForSleep"),
            }
        }
        if let Some(c) = be.hw1_client.clone() {
            match c.changes().await {
                Ok(mut s) => {
                    let me = self.clone();
                    self.spawn(async move {
                        while let Some(ch) = s.next().await {
                            me.hw1_change(&ch);
                        }
                    });
                }
                Err(_) => tracing::warn!("cannot subscribe to the Hw1 provider's Changed signal"),
            }
        }
        let mut watches = Vec::new();
        if let Some(session) = be.session.clone() {
            watches.push((session, SOM_NAME, SOM_PATH, &[SOM_NAME][..]));
        }
        if let Some(system) = be.system.clone() {
            watches.push((system, PPD_NAME, PPD_PATH, &SYSTEM_NAMES[..]));
        }
        for (conn, name, path, owners) in watches {
            if let Some(mut s) = properties_changed(&conn, name, path).await {
                let me = self.clone();
                self.spawn(async move {
                    while let Some(sig) = s.next().await {
                        let Ok(args) = sig.args() else { continue };
                        let iface = args.interface_name().as_str().to_owned();
                        let knob = if iface == PPD_NAME {
                            Some(Knob::Energy)
                        } else {
                            HwInterface::from_dbus_name(&iface).map(super::knobs::knob_of_interface)
                        };
                        if let Some(k) = knob {
                            me.observe(k).await;
                        }
                    }
                });
            } else {
                tracing::warn!(name, "cannot subscribe to PropertiesChanged");
            }
            if let Some(mut s) = name_owner_changed(&conn).await {
                let me = self.clone();
                self.spawn(async move {
                    while let Some(sig) = s.next().await {
                        let Ok(args) = sig.args() else { continue };
                        let n = args.name().as_str();
                        if owners.contains(&n) || n.starts_with(bathys_system::hw1::PREFIX) {
                            me.refresh(true).await;
                        }
                    }
                });
            } else {
                tracing::warn!("cannot subscribe to NameOwnerChanged");
            }
        }
    }

    fn stop_tasks(&self) {
        for t in self.tasks.lock().unwrap_or_else(|p| p.into_inner()).drain(..) {
            t.abort();
        }
    }
}

/// `PropertiesChanged` of `name` at `path`, subscribed (the match rule is in place on return).
async fn properties_changed(
    conn: &zbus::Connection,
    name: &'static str,
    path: &'static str,
) -> Option<zbus::fdo::PropertiesChangedStream> {
    let b = zbus::fdo::PropertiesProxy::builder(conn).destination(name).and_then(|b| b.path(path)).ok()?;
    let proxy = b.cache_properties(zbus::proxy::CacheProperties::No).build().await.ok()?;
    proxy.receive_properties_changed().await.ok()
}

/// The bus's `NameOwnerChanged`, subscribed.
async fn name_owner_changed(conn: &zbus::Connection) -> Option<zbus::fdo::NameOwnerChangedStream> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
    dbus.receive_name_owner_changed().await.ok()
}

const SOM_NAME: &str = bathys_system::steamos_manager::BUS_NAME;
const SOM_PATH: &str = bathys_system::steamos_manager::MANAGER_PATH;
const PPD_NAME: &str = bathys_system::power_profiles::BUS_NAME;
const PPD_PATH: &str = bathys_system::power_profiles::PATH;
const SYSTEM_NAMES: [&str; 3] =
    [bathys_system::power_profiles::BUS_NAME, bathys_system::hw1::BUS_NAME, "org.shadowblip.PowerStation"];

/// The knobs hostd observes itself (the provider reports its own through `Changed`).
const OBSERVED: [Knob; 9] = [
    Knob::Tdp,
    Knob::Gpu,
    Knob::GpuPowerProfile,
    Knob::Profile,
    Knob::CpuBoost,
    Knob::ChargeLimit,
    Knob::Governor,
    Knob::Energy,
    Knob::Fan,
];

/// M5's hardware service.
pub struct HostHardware {
    core: Arc<Core>,
}

impl std::fmt::Debug for HostHardware {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostHardware").finish_non_exhaustive()
    }
}

impl HostHardware {
    /// A service over `ctx` (backends connect at start).
    pub fn new(ctx: HostCtx, config: HardwareConfig) -> HostHardware {
        HostHardware { core: Arc::new(Core::new(ctx, config)) }
    }

    /// The core (tests).
    pub fn core(&self) -> &Arc<Core> {
        &self.core
    }
}

#[async_trait]
impl Component for HostHardware {
    /// Connect the backends, load `hardware.json`, clear any look, restore the knobs an earlier
    /// run left recorded, release everything in safe mode, start the watchers, and apply the
    /// rules when hostd starts in Game Mode.
    async fn start(&self) -> Result<(), crate::StartError> {
        let c = &self.core;
        let gamescope = super::looks::SessionPaths {
            runtime_dir: c.ctx.paths().runtime_dir.parent().map(PathBuf::from),
            environment_file: Some(c.ctx.gamescope_env_file().to_path_buf()),
        };
        let be = Backends::connect(&c.cfg, &c.revocations, gamescope).await;
        *c.be.write().unwrap_or_else(|p| p.into_inner()) = Arc::new(be);
        let (file, how) = store::load(&c.ctx.paths().hardware_file(), c.ctx.now_ms());
        if let store::Loaded::Corrupt { .. } = how {
            c.ctx.emit(Event::HealthChanged);
        }
        c.st().file = file;
        // §5.3: the active look is cleared at every hostd start.
        if let Ok(control) = c.be().looks.control(&c.ctx.gamescope_env()) {
            let _ = control.clear().await;
        }
        let _ = std::fs::remove_dir_all(c.looks_dir());
        c.restore_previous_run().await;
        if c.safe() {
            let be = c.be();
            if let Err(e) = be.hw1.release(&[]).await {
                tracing::warn!(code = e.code(), "safe mode: releasing the provider's knobs failed");
            }
            if let Err(e) = be.energy.release_all().await {
                tracing::warn!(code = e.code(), "safe mode: releasing energy holds failed");
            }
        }
        let running = c.ctx.svc().steam.running_apps();
        c.st().apps.running(&running);
        c.power_tick().await;
        c.refresh(false).await;
        c.baseline().await;
        c.start_tasks().await;
        if !c.safe() && !c.ctx.gamescope_env().is_empty() {
            c.apply_rules("hostd start").await;
        }
        Ok(())
    }

    /// End every lease (restoring the knobs) and clear the look.
    async fn shutdown(&self) {
        let c = &self.core;
        c.stop_tasks();
        let leases = c.st().leases.all();
        for (k, _) in leases {
            c.end_lease(k, LeaseEnd::Shutdown).await;
        }
        let active = c.st().look.active.as_ref().map(|a| a.plugin.clone());
        if let Some(p) = active {
            c.clear_look_of(&p).await;
        }
    }
}

#[async_trait]
impl Hardware for HostHardware {
    async fn call(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value> {
        self.core.call(call, method, p).await
    }

    async fn state(&self) -> RpcResult<HardwareStateResult> {
        Ok(report::state(&self.core).await)
    }

    async fn release(&self, knob: Knob) -> RpcResult<()> {
        if !knob.is_leased() {
            return Err(rpc_err(ErrorCode::Einval, format!("`{knob}` is not a leased knob")));
        }
        self.core.end_lease(knob, LeaseEnd::User).await;
        Ok(())
    }

    async fn take_control(&self, knob: Knob) -> RpcResult<()> {
        if !knob.is_leased() {
            return Err(rpc_err(ErrorCode::Einval, format!("`{knob}` is not a leased knob")));
        }
        self.core.no_writes_in_safe_mode()?;
        self.core.take_control(knob).await?;
        self.core.apply_rules("take control").await;
        Ok(())
    }

    async fn move_lease(&self, knob: Knob, to: &PluginId) -> RpcResult<()> {
        if !knob.is_leased() {
            return Err(rpc_err(ErrorCode::Einval, format!("`{knob}` is not a leased knob")));
        }
        let rec = self.core.ctx.svc().registry.get(to);
        let ok = rec.as_ref().is_some_and(|r| r.enabled && r.revoked.is_none() && r.ctx.has(knob.permission()));
        if !ok {
            return Err(rpc_err(
                ErrorCode::Einval,
                format!("{to} does not hold `{}` (or is not enabled)", knob.permission().as_str()),
            ));
        }
        self.core.end_lease(knob, LeaseEnd::Moved).await;
        self.core.st().leases.take(knob, to, false);
        self.core.changed(knob, ChangeReason::LeaseEnded);
        self.core.apply_rules("lease moved").await;
        Ok(())
    }

    async fn reset_confirm(&self, plugin: &PluginId, knob: Option<Knob>) -> RpcResult<()> {
        if let Some(k) = knob {
            if k.confirm().is_none() {
                return Err(rpc_err(ErrorCode::Einval, format!("`{k}` has no host confirm")));
            }
        }
        confirm::withdraw(&self.core.ctx, plugin, knob)
    }

    async fn plugin_deactivated(&self, plugin: &PluginId, reason: DeactivateReason) {
        self.core.deactivated(plugin, reason).await;
    }

    async fn health(&self) -> HardwareHealth {
        report::health(&self.core).await
    }

    fn consent_envelope(&self) -> BTreeMap<Permission, Vec<ConsentLine>> {
        self.core.st().envelope.clone()
    }

    fn set_provider_revocations(&self, revoked: Vec<(String, semver::VersionReq)>) {
        self.core.revocations.set_catalog(revoked);
        let c = self.core.clone();
        tokio::spawn(async move { c.refresh(true).await });
    }
}
