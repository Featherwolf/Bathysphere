// SPDX-License-Identifier: GPL-2.0-or-later
//! M5 hardware (Phase H, §11): the knob registry, backends, leases, confirms, rules, read-back,
//! `system.*` and `display.look.*` broker methods, hardware ops and health.
//!
//! **Owner: M5.** The [`Hardware`] trait is the contract (additive changes only during the
//! parallel phase). Backends are bathys-system's traits (`HardwareControl`, `EnergyControl`,
//! `Hw1Control`, `LookControl`, logind, sysinfo), chosen by [`HardwareConfig`].
//!
//! What M5 implements:
//! - backend resolution per knob in §11.2 order (steamos-manager local, steamos-manager relayed
//!   remote, power-profiles-daemon or tuned-ppd, Hw1), re-resolved at start, on
//!   `NameOwnerChanged` and before each call; every call introspects (nothing is cached);
//!   hostd's DMI bounds table and the hard limits intersected with the backend's ranges and the
//!   provider's `Describe`; out of range → `EINVAL`, never clamped; every write read back within
//!   1 s (`EBUSY` naming the owner on a mismatch) ([`knobs`], [`methods`]);
//! - leases (§4) for `governor`, `energy`, `boost`, `epp`, `cpuLimits`, `socBalance`, `gpuRange`,
//!   `fan`, `chargeBehaviour`: taken by a set or an accepted rule, `EBUSY` naming the holder,
//!   ended on `system.hardware.release`, [`Hardware::plugin_deactivated`], loss of the knob's
//!   permission, the user's Release, safe mode and [`crate::Component::shutdown`], with the knob
//!   restored (the provider's `Release`, power-profiles-daemon `ReleaseProfile`, or for
//!   `governor` and a steamos-manager fan the value recorded before the plugin's first write,
//!   written only if the knob still holds the plugin's last value) ([`leases`], [`service`]);
//! - Steam-owned knobs (`tdp`, `gpu`, `gpuPowerProfile`, `profile`, `cpuBoost`, `chargeLimit`): no
//!   lease, an open surface needed, last writer wins, never re-asserted;
//! - hardware confirms (first non-default fan mode, first charge behaviour other than `auto`,
//!   first charge limit below 80) through [`crate::broker::Dialogs::show`] on a Home or overlay
//!   connection ([`crate::supervisor::DialogTarget::HomeOrOverlay`]), remembered per plugin
//!   version in `StateFile::hardware_confirms`; no such surface → `EBUSY` ("confirm in
//!   Bathysphere Home"); withdrawn on `hardware.confirm.reset` and on a provider safety revert
//!   (`reverted-temperature`, `reverted-sensor`) while that plugin held the knob ([`confirm`]);
//! - `system.profiles` rules (§11.8) in `state/hardware.json`, applied on app started and
//!   stopped, `power.ac` (2 s debounce), a `batteryBelow` crossing (2-point hysteresis), resume
//!   (+3 s), hostd start in Game Mode, and rule, lease or Take control changes, without the
//!   sandbox ([`rules`], [`store`]);
//! - anti-fight: hostd never re-asserts a value, never writes a Steam-owned knob on its own,
//!   skips knobs a backend (or hostd's own observation) marks overridden until Take control,
//!   leaves EPP alone while power-profiles-daemon or tuned runs, and reports co-writers from the
//!   conflict table ([`conflicts`]);
//! - safe mode: no hardware writes, no rules, every lease released at start;
//! - `system.info`, `system.sensors.read` ([`sysfs`]), `system.power.conflicts`
//!   ([`conflicts`]), `display.look.*` ([`looks`]: the `.cube` parsed and re-serialised by hostd,
//!   the active look suspended while [`crate::events::Event::HostUiShown`] says host UI is
//!   shown, cleared at every start and when its plugin is deactivated);
//! - events it produces: `battery.changed`, `power.ac`, `session.suspend`, `session.resume`,
//!   `hardware.changed` (as [`crate::events::Event::Plugin`]) and
//!   [`crate::events::Event::HardwareStateChanged`] for the `hardware.changed` push;
//! - `health.hardware`, `hardware.state` and the consent lines ([`report`]).
//!
//! Tests: unit tests against bathys-system's in-memory fakes ([`HardwareBackends::Fake`]) with a
//! test supervisor and dialog service; D-Bus-level tests (`tests/hardware_*.rs`) against
//! `bathys_system::bus_fakes` and a steamos-manager fake on private buses
//! ([`HardwareBackends::Buses`]).

pub mod backends;
pub mod confirm;
pub mod conflicts;
pub mod knobs;
pub mod leases;
pub mod looks;
pub mod methods;
pub mod report;
pub mod rules;
pub mod service;
pub mod store;
pub mod sysfs;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::Value;

use bathys_proto::api::{HardwareHealth, HardwareStateResult};
use bathys_proto::consent::ConsentLine;
use bathys_proto::hardware::Knob;
use bathys_proto::paths::Paths;
use bathys_system::bluez::FakeBluetooth;
use bathys_system::gamescope::looks::FakeLooks;
use bathys_system::hw1::FakeHw1;
use bathys_system::power_profiles::FakePowerProfiles;
use bathys_system::steamos_manager::FakeHardware;

use crate::ctx::HostCtx;
use crate::types::{CallCtx, DeactivateReason, Permission, PluginId, RpcResult};
use crate::Component;

pub use backends::FakeSleep;

/// Which hardware backends to use.
#[derive(Debug, Clone)]
pub enum HardwareBackends {
    /// The real session and system buses (steamos-manager, power-profiles-daemon or tuned-ppd,
    /// logind, the Hw1 provider) and gamescope, connected at start.
    System,
    /// bathys-system's in-memory fakes. Clones share state, so a test keeps a handle and
    /// inspects or changes the fake while hostd runs.
    Fake {
        /// steamos-manager.
        steamos: FakeHardware,
        /// power-profiles-daemon.
        energy: FakePowerProfiles,
        /// The Hw1 provider (`None`: not installed).
        hw1: Option<FakeHw1>,
        /// gamescope looks.
        looks: FakeLooks,
        /// logind's `PrepareForSleep` (the test sends [`bathys_system::logind::SleepEvent`]s).
        sleep: FakeSleep,
        /// BlueZ.
        bluetooth: FakeBluetooth,
    },
    /// Real clients on explicit D-Bus addresses (private buses running `bus_fakes`).
    Buses {
        /// Session bus address (steamos-manager).
        session: String,
        /// System bus address (power-profiles-daemon, logind, Hw1).
        system: String,
        /// Looks: a fake, or `None` for the gamescope session (none in tests: `ENOTSUP`).
        looks: Option<FakeLooks>,
    },
}

/// Hardware timing. The defaults are the spec's values; tests shorten the polling intervals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HardwareTiming {
    /// How long a write may take to read back (§5.3: 1 s).
    pub read_back: Duration,
    /// Interval between read-back polls.
    pub read_back_poll: Duration,
    /// How often `power_supply` is read for `battery.changed`, `power.ac` and the rules.
    pub power_poll: Duration,
    /// `power.ac` debounce before rules apply (§11.8: 2 s).
    pub ac_debounce: Duration,
    /// Delay after resume before rules apply (§11.8: 3 s).
    pub resume_delay: Duration,
    /// How often the in-memory fakes are polled for changes (fake backends only; D-Bus backends
    /// send signals).
    pub fake_poll: Duration,
    /// How often consent envelopes, availability and conflicts are refreshed without a signal.
    pub refresh: Duration,
}

impl Default for HardwareTiming {
    fn default() -> HardwareTiming {
        HardwareTiming {
            read_back: Duration::from_secs(1),
            read_back_poll: Duration::from_millis(50),
            power_poll: Duration::from_secs(2),
            ac_debounce: Duration::from_secs(2),
            resume_delay: Duration::from_secs(3),
            fake_poll: Duration::from_millis(250),
            refresh: Duration::from_secs(30),
        }
    }
}

/// M5 configuration.
#[derive(Debug, Clone)]
pub struct HardwareConfig {
    /// Backends.
    pub backends: HardwareBackends,
    /// Root for sysfs, `/proc`, `/etc/os-release`, unit files and steamos-manager's `remotes.d`
    /// (`/` in production; a fixture tree in tests).
    pub fs_root: PathBuf,
    /// The user's home (Decky's plugin folder for the conflict table); `None`: not checked.
    pub home: Option<PathBuf>,
    /// Timing.
    pub timing: HardwareTiming,
}

impl HardwareConfig {
    /// The real device.
    pub fn production(paths: &Paths) -> HardwareConfig {
        HardwareConfig {
            backends: HardwareBackends::System,
            fs_root: PathBuf::from("/"),
            home: paths.home.clone(),
            timing: HardwareTiming::default(),
        }
    }

    /// Tests: a Steam Deck-shaped steamos-manager fake, a power-profiles-daemon fake, no Hw1
    /// provider, fake looks, an idle sleep source, an empty `<BATHYS_HOME>/sys-root` and
    /// `<BATHYS_HOME>/home`.
    pub fn fake(paths: &Paths) -> HardwareConfig {
        let root = paths.data_dir.parent().map(PathBuf::from).unwrap_or_else(|| paths.data_dir.clone());
        HardwareConfig {
            backends: HardwareBackends::Fake {
                steamos: FakeHardware::steam_deck(),
                energy: FakePowerProfiles::new(),
                hw1: None,
                looks: FakeLooks::new(),
                sleep: FakeSleep::new(),
                bluetooth: FakeBluetooth::new(),
            },
            fs_root: root.join("sys-root"),
            home: Some(root.join("home")),
            timing: HardwareTiming::default(),
        }
    }
}

/// The hardware contract.
#[async_trait]
pub trait Hardware: Component {
    /// Serve a broker method routed to M5 (`system.*`, `display.look.*`; `p` normalized,
    /// permission and layer authorized, per-method rates checked by the broker). Errors per
    /// §5.3: `ENOTSUP` with the reason for an absent backend, `EINVAL` out of range (nothing
    /// written), `EBUSY` for another plugin's lease, a read-back mismatch or a needed confirm
    /// without Home/overlay, `EPERM` without an open surface for set methods, a declined
    /// confirm or in safe mode, `ERATE` from the provider.
    async fn call(&self, call: &CallCtx, method: &str, p: &Value) -> RpcResult<Value>;

    /// `hardware.state` (§8.2): provider and knobs as health shows them.
    async fn state(&self) -> RpcResult<HardwareStateResult>;

    /// `hardware.release {knob}`: end the knob's lease whoever holds it and restore it.
    /// Errors: `EINVAL` for a knob without leases.
    async fn release(&self, knob: Knob) -> RpcResult<()>;

    /// `hardware.takeControl {knob}`: clear the override and apply the held value once (the
    /// provider's `TakeControl`; for steamos-manager and power-profiles-daemon knobs hostd
    /// writes the lease holder's last value once), then apply the rules. Errors: `EINVAL` for a
    /// knob without leases, `ENOTSUP` without a backend, `EPERM` in safe mode.
    async fn take_control(&self, knob: Knob) -> RpcResult<()>;

    /// `hardware.lease.move {knob, plugin}`: end the holder's lease and give it to `to`, which
    /// must hold the knob's permission (`EINVAL`), then apply `to`'s rules for the knob.
    async fn move_lease(&self, knob: Knob, to: &PluginId) -> RpcResult<()>;

    /// `hardware.confirm.reset {plugin, knob?}`: withdraw remembered confirms.
    async fn reset_confirm(&self, plugin: &PluginId, knob: Option<Knob>) -> RpcResult<()>;

    /// The plugin stopped being active (disable, uninstall, revocation, crash suspension,
    /// permission loss, replacement): end its leases and restore the knobs, clear its look, stop
    /// applying its rules (an uninstall also deletes them). Called directly by the registry and
    /// supervisor (not via the bus) so a lease can never outlive its plugin.
    async fn plugin_deactivated(&self, plugin: &PluginId, reason: DeactivateReason);

    /// `health.hardware`.
    async fn health(&self) -> HardwareHealth;

    /// This device's consent envelope (§4.1): the `hw.*` lines of each hardware permission it
    /// serves, none for `system.profiles`; a permission it cannot serve has no entry (`hw.none`).
    fn consent_envelope(&self) -> BTreeMap<Permission, Vec<ConsentLine>>;

    /// The catalog's `revocations.json` `providers` entries (§9.1, §4 "Revocation"), as
    /// `(ProviderName, ProviderVersion range)`. They are added to hostd's shipped known-bad
    /// table (which they can never shrink); a revoked provider is not used (provider state
    /// `revoked`, every Hw1 knob `ENOTSUP`). The registry calls this after each catalog refresh.
    fn set_provider_revocations(&self, _revoked: Vec<(String, semver::VersionReq)>) {}
}

/// Build M5's hardware service.
pub fn build(ctx: &HostCtx, config: HardwareConfig) -> Arc<dyn Hardware> {
    Arc::new(service::HostHardware::new(ctx.clone(), config))
}
