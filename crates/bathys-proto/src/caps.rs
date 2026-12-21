// SPDX-License-Identifier: MIT
//! Capability table: broker method → required permission and base layer (§3.3, §5.3), per-method
//! limits, user activation, and the event table of §5.2.
//!
//! The broker in hostd checks every runtime `call` with [`authorize`]: unknown methods fail with
//! `EINVAL`, methods whose permission is not granted or whose base layer the plugin did not
//! declare fail with `EPERM` (§5.3, fail closed). The base-layer check holds by construction
//! (a granted permission's base layer is always declared, [`crate::manifest::Manifest::declared_layers`]);
//! [`authorize`] still asserts it.
//!
//! "Always allowed" (§3.3 first row): `log` and `timers` (the protocol messages `log`,
//! `timer.set`, `timer.clear`, [`ALWAYS_ALLOWED_MESSAGES`]) and the broker methods whose
//! [`MethodSpec::permission`] is `None`.

use crate::layers::{Layer, LayerSet};
use crate::manifest::Permission;
use crate::rpc::ErrorCode;

/// One broker method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MethodSpec {
    /// Method name as sent in `call.m`.
    pub name: &'static str,
    /// Permission it needs; `None` = always allowed.
    pub permission: Option<Permission>,
}

impl MethodSpec {
    /// The base layer of the method's permission (`None` for always-allowed methods).
    pub const fn layer(&self) -> Option<Layer> {
        match self.permission {
            Some(p) => Some(p.layer()),
            None => None,
        }
    }
}

const fn m(name: &'static str, permission: Option<Permission>) -> MethodSpec {
    MethodSpec { name, permission }
}

use Permission as P;

/// Every broker method of §5.3, in spec order.
pub const METHODS: &[MethodSpec] = &[
    m("plugin.info", None),
    m("plugin.asset.read", None),
    m("settings.get", None),
    m("events.subscribe", None),
    m("storage.get", Some(P::Storage)),
    m("storage.set", Some(P::Storage)),
    m("storage.delete", Some(P::Storage)),
    m("storage.keys", Some(P::Storage)),
    m("secrets.get", Some(P::Secrets)),
    m("secrets.set", Some(P::Secrets)),
    m("secrets.delete", Some(P::Secrets)),
    m("fs.read", Some(P::FilesPlugin)),
    m("fs.write", Some(P::FilesPlugin)),
    m("fs.list", Some(P::FilesPlugin)),
    m("fs.delete", Some(P::FilesPlugin)),
    m("fs.stat", Some(P::FilesPlugin)),
    m("fs.home.read", Some(P::FsHomeRead)),
    m("fs.home.stat", Some(P::FsHomeRead)),
    m("fs.system.read", Some(P::FsSystemRead)),
    m("fs.system.stat", Some(P::FsSystemRead)),
    m("toasts.show", Some(P::Notifications)),
    m("net.fetch", Some(P::Network)),
    m("steam.apps.list", Some(P::SteamAppsRead)),
    m("steam.apps.library", Some(P::SteamAppsRead)),
    m("steam.apps.details", Some(P::SteamAppsRead)),
    m("steam.apps.current", Some(P::SteamAppsRead)),
    m("steam.apps.launch", Some(P::SteamAppsLaunch)),
    m("steam.apps.launchOptions.get", Some(P::SteamAppsLaunchOptions)),
    m("steam.apps.launchOptions.set", Some(P::SteamAppsLaunchOptions)),
    m("steam.gamefiles.find", Some(P::SteamGamefilesRead)),
    m("steam.gamefiles.stat", Some(P::SteamGamefilesRead)),
    m("steam.gamefiles.read", Some(P::SteamGamefilesRead)),
    m("steam.gamefiles.fileVersion", Some(P::SteamGamefilesRead)),
    m("steam.user.current", Some(P::SteamUserRead)),
    m("steam.texts.get", None),
    m("steam.artwork.set", Some(P::SteamArtwork)),
    m("steam.artwork.reset", Some(P::SteamArtwork)),
    m("steam.storage.usage", Some(P::SteamStorage)),
    m("steam.storage.clear", Some(P::SteamStorage)),
    m("steam.movies.set", Some(P::SteamMovies)),
    m("steam.movies.reset", Some(P::SteamMovies)),
    m("steam.home.suggest", Some(P::SteamHome)),
    m("steam.home.clear", Some(P::SteamHome)),
    m("system.info", Some(P::SystemInfo)),
    m("system.hardware.get", Some(P::SystemInfo)),
    m("system.hardware.release", None),
    m("system.sensors.read", Some(P::SystemSensors)),
    m("system.tdp.get", Some(P::SystemPerformance)),
    m("system.tdp.set", Some(P::SystemPerformance)),
    m("system.gpu.get", Some(P::SystemPerformance)),
    m("system.gpu.set", Some(P::SystemPerformance)),
    m("system.gpu.powerProfile.get", Some(P::SystemPerformance)),
    m("system.gpu.powerProfile.set", Some(P::SystemPerformance)),
    m("system.gpu.range.get", Some(P::SystemPowerAdvanced)),
    m("system.gpu.range.set", Some(P::SystemPowerAdvanced)),
    m("system.profile.get", Some(P::SystemPerformance)),
    m("system.profile.set", Some(P::SystemPerformance)),
    m("system.cpuBoost.get", Some(P::SystemPerformance)),
    m("system.cpuBoost.set", Some(P::SystemPerformance)),
    m("system.cpuGovernor.get", Some(P::SystemPerformance)),
    m("system.cpuGovernor.set", Some(P::SystemPerformance)),
    m("system.energy.get", Some(P::SystemPerformance)),
    m("system.energy.set", Some(P::SystemPerformance)),
    m("system.boost.get", Some(P::SystemPerformance)),
    m("system.boost.set", Some(P::SystemPerformance)),
    m("system.epp.get", Some(P::SystemPowerAdvanced)),
    m("system.epp.set", Some(P::SystemPowerAdvanced)),
    m("system.cpuLimits.get", Some(P::SystemPowerAdvanced)),
    m("system.cpuLimits.set", Some(P::SystemPowerAdvanced)),
    m("system.socBalance.get", Some(P::SystemPowerAdvanced)),
    m("system.socBalance.set", Some(P::SystemPowerAdvanced)),
    m("system.power.conflicts", Some(P::SystemPerformance)),
    m("system.chargeLimit.get", Some(P::SystemBattery)),
    m("system.chargeLimit.set", Some(P::SystemBattery)),
    m("system.chargeBehaviour.get", Some(P::SystemBattery)),
    m("system.chargeBehaviour.set", Some(P::SystemBattery)),
    m("system.fan.get", Some(P::SystemFan)),
    m("system.fan.set", Some(P::SystemFan)),
    m("system.profiles.get", Some(P::SystemProfiles)),
    m("system.profiles.set", Some(P::SystemProfiles)),
    m("system.profiles.clear", Some(P::SystemProfiles)),
    m("system.bluetooth.get", Some(P::SystemBluetooth)),
    m("system.bluetooth.set", Some(P::SystemBluetooth)),
    m("system.bluetooth.connect", Some(P::SystemBluetooth)),
    m("display.look.set", Some(P::DisplayLooks)),
    m("display.look.clear", Some(P::DisplayLooks)),
    m("session.env.read", Some(P::SessionEnvRead)),
    m("systemd.user.units", Some(P::SystemdUserRead)),
    m("clipboard.write", Some(P::ClipboardWrite)),
    m("steam.call", Some(P::SteamShim)),
    m("steam.store.get", Some(P::SteamShim)),
    m("steam.unregister", Some(P::SteamShim)),
    m("ui.refresh", None),
    m("ui.confirm", None),
    m("ui.details", None),
    m("ui.modal.open", None),
    m("ui.modal.close", None),
    m("ui.openUrl", Some(P::UiOpenUrl)),
    m("ui.navigate", None),
    m("ui.styles", None),
    m("ui.ref", None),
    m("backend.call", None),
    m("actions.run", None),
];

/// Runtime → host protocol messages (§5.2) that need no permission and are not broker calls:
/// `log` (§3.3 "log") and `timer.set`/`timer.clear` (§3.3 "timers").
pub const ALWAYS_ALLOWED_MESSAGES: &[&str] = &["log", "timer.set", "timer.clear"];

/// A method name that is not in [`METHODS`]. Maps to [`ErrorCode::Einval`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown method `{0}`")]
pub struct UnknownMethod(pub String);

/// Look up a broker method.
pub fn method_spec(method: &str) -> Result<&'static MethodSpec, UnknownMethod> {
    METHODS.iter().find(|s| s.name == method).ok_or_else(|| UnknownMethod(method.to_owned()))
}

/// The permission `method` needs: `Ok(None)` if always allowed, `Err` for unknown methods.
pub fn required_permission(method: &str) -> Result<Option<Permission>, UnknownMethod> {
    method_spec(method).map(|s| s.permission)
}

/// The base layer of `method`: `Ok(None)` for always-allowed methods.
pub fn method_layer(method: &str) -> Result<Option<Layer>, UnknownMethod> {
    method_spec(method).map(|s| s.layer())
}

/// The methods a permission allows (none for `steam.shortcuts.read`, which only widens
/// `steam.apps.list` and `steam.apps.details`, see [`WIDENS`]).
pub fn methods_for(p: Permission) -> impl Iterator<Item = &'static str> {
    METHODS.iter().filter(move |s| s.permission == Some(p)).map(|s| s.name)
}

/// A permission that widens other methods' results (§3.3 "adds … to … results"): the methods
/// work without it, and return more with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Widening {
    /// The permission.
    pub permission: Permission,
    /// The methods whose results it widens.
    pub methods: &'static [&'static str],
    /// What it adds (the §3.3 wording).
    pub adds: &'static str,
}

/// Every [`Widening`] (§3.3), exported as `widens` in `schemas/gen/proto-tables.json` for
/// plugin-cli and tools/review: a call to one of `methods` is a use of the permission, but never
/// makes an undeclared permission look needed.
pub const WIDENS: &[Widening] = &[
    Widening {
        permission: Permission::SteamShortcutsRead,
        methods: &["steam.apps.list", "steam.apps.details"],
        adds: "the shortcut field to steam.apps.details results and shortcuts to steam.apps.list",
    },
    Widening {
        permission: Permission::SystemPowerAdvanced,
        methods: &["system.sensors.read"],
        adds: "the packageW field to system.sensors.read results",
    },
];

/// The methods whose results `p` widens ([`WIDENS`]).
pub fn widened_by(p: Permission) -> &'static [&'static str] {
    WIDENS.iter().find(|w| w.permission == p).map_or(&[], |w| w.methods)
}

/// Why the broker refused a call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Denied {
    /// The method (or event) does not exist.
    #[error("unknown method `{0}`")]
    UnknownMethod(String),
    /// The event name does not exist.
    #[error("unknown event `{0}`")]
    UnknownEvent(String),
    /// The permission is not granted.
    #[error("`{method}` needs permission `{permission}`, which is not granted")]
    NotGranted {
        /// Method or event.
        method: String,
        /// Missing permission.
        permission: Permission,
    },
    /// The plugin did not declare the layer the method or event needs.
    #[error("`{method}` needs layer {layer}, which the plugin does not declare")]
    LayerNotDeclared {
        /// Method or event.
        method: String,
        /// Undeclared layer.
        layer: Layer,
    },
}

impl Denied {
    /// The runtime error code for this refusal (`EINVAL` for unknown names, else `EPERM`).
    pub const fn code(&self) -> ErrorCode {
        match self {
            Denied::UnknownMethod(_) | Denied::UnknownEvent(_) => ErrorCode::Einval,
            Denied::NotGranted { .. } | Denied::LayerNotDeclared { .. } => ErrorCode::Eperm,
        }
    }
}

/// Broker gate (§4 "Broker", §3.3): may a plugin with `granted` permissions and `declared` layers
/// call `method`?
///
/// This checks only the static table; per-call rules (network hosts, quotas, rate limits, the
/// plugin-callable allowlist, user activation, whether the layer is healthy on this device) are
/// the broker's job.
pub fn authorize(method: &str, granted: &[Permission], declared: LayerSet) -> Result<&'static MethodSpec, Denied> {
    let spec = method_spec(method).map_err(|e| Denied::UnknownMethod(e.0))?;
    if let Some(p) = spec.permission {
        if !granted.contains(&p) {
            return Err(Denied::NotGranted { method: spec.name.to_owned(), permission: p });
        }
        if !declared.contains(p.layer()) {
            return Err(Denied::LayerNotDeclared { method: spec.name.to_owned(), layer: p.layer() });
        }
    }
    Ok(spec)
}

// ---------------------------------------------------------------------------------------------
// Limits and user activation (§5.3)
// ---------------------------------------------------------------------------------------------

/// A per-plugin rate limit beyond the broker's 50/s ([`crate::rpc::broker::limits::CALLS_PER_SECOND`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    /// The methods it covers.
    pub methods: &'static [&'static str],
    /// One budget shared by all `methods` (else one budget per method).
    pub shared: bool,
    /// Calls allowed …
    pub max: u32,
    /// … per this many milliseconds.
    pub per_ms: u64,
    /// The budget is per surface instance (`ui.refresh`), not per plugin.
    pub per_instance: bool,
}

/// A limit on calls not yet answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InFlightLimit {
    /// The methods it covers (one shared count).
    pub methods: &'static [&'static str],
    /// At most this many in flight.
    pub max: u32,
}

/// The `system.*.set` methods.
pub const SYSTEM_SET_METHODS: &[&str] = &[
    "system.tdp.set",
    "system.gpu.set",
    "system.gpu.powerProfile.set",
    "system.gpu.range.set",
    "system.profile.set",
    "system.cpuBoost.set",
    "system.cpuGovernor.set",
    "system.energy.set",
    "system.boost.set",
    "system.epp.set",
    "system.cpuLimits.set",
    "system.socBalance.set",
    "system.chargeLimit.set",
    "system.chargeBehaviour.set",
    "system.fan.set",
    "system.profiles.set",
];

/// Phase H methods that need an open surface of the plugin (§3.3, §5.3): every `system.*.set`
/// except `system.profiles.set`, which takes leases at set time but applies later.
pub fn needs_open_surface(method: &str) -> bool {
    SYSTEM_SET_METHODS.contains(&method) && method != "system.profiles.set"
}

const fn rate(methods: &'static [&'static str], shared: bool, max: u32, per_ms: u64) -> RateLimit {
    RateLimit { methods, shared, max, per_ms, per_instance: false }
}

/// Per-method rate limits of §5.3 (`ERATE`).
pub const RATE_LIMITS: &[RateLimit] = &[
    rate(&["steam.call", "steam.store.get"], true, 10, 1000),
    rate(SYSTEM_SET_METHODS, false, 2, 1000),
    rate(&["system.chargeLimit.set", "system.chargeBehaviour.set"], false, 1, 10_000),
    rate(&["system.profiles.set"], false, 1, 1000),
    rate(&["steam.gamefiles.find"], false, 1, 1000),
    rate(&["system.sensors.read"], false, 2, 1000),
    rate(&["steam.apps.launch"], false, 1, 30_000),
    rate(&["steam.storage.usage"], false, 2, 1000),
    rate(&["steam.apps.library"], false, 30, 60_000),
    rate(&["steam.home.suggest", "steam.home.clear"], false, 10, 60_000),
    rate(&["steam.movies.set"], false, 3, 1000),
    rate(&["system.bluetooth.get"], false, 4, 1000),
    rate(&["system.bluetooth.set", "system.bluetooth.connect"], false, 2, 1000),
    rate(&["toasts.show"], false, 1, 1000),
    rate(&["toasts.show"], false, 10, 60_000),
    RateLimit { methods: &["ui.refresh"], shared: false, max: 4, per_ms: 1000, per_instance: true },
    rate(&["ui.styles"], false, 2, 1000),
    rate(&["ui.modal.open", "ui.confirm", "ui.details"], false, 2, 1000),
    RateLimit { methods: &["ui.ref"], shared: false, max: 20, per_ms: 1000, per_instance: true },
];

/// In-flight limits of §5.3 (`ERATE`).
pub const IN_FLIGHT_LIMITS: &[InFlightLimit] = &[
    InFlightLimit { methods: &["steam.call", "steam.store.get"], max: 2 },
    InFlightLimit { methods: &["net.fetch"], max: 8 },
    InFlightLimit { methods: SYSTEM_SET_METHODS, max: 1 },
    InFlightLimit { methods: &["steam.gamefiles.find"], max: 1 },
    InFlightLimit { methods: &["steam.apps.library"], max: 1 },
    InFlightLimit { methods: &["steam.storage.usage", "steam.storage.clear"], max: 1 },
    InFlightLimit { methods: &["system.bluetooth.get"], max: 1 },
    InFlightLimit { methods: &["system.bluetooth.set", "system.bluetooth.connect"], max: 1 },
];

/// The rate limits that apply to `method`.
pub fn rate_limits(method: &str) -> impl Iterator<Item = &'static RateLimit> + '_ {
    RATE_LIMITS.iter().filter(move |l| l.methods.contains(&method))
}

/// The in-flight limits that apply to `method`.
pub fn in_flight_limits(method: &str) -> impl Iterator<Item = &'static InFlightLimit> + '_ {
    IN_FLIGHT_LIMITS.iter().filter(move |l| l.methods.contains(&method))
}

/// Methods that consume a user activation (§5.3) and how recent it must be, in milliseconds (time
/// while a host dialog of the plugin is open does not count). `ui.navigate` needs one only for a
/// path that opens a route or a Steam page (§5.6).
pub const ACTIVATION_WINDOWS: &[(&str, u64)] =
    &[("steam.apps.launch", 5000), ("clipboard.write", 2000), ("ui.openUrl", 2000), ("ui.navigate", 2000), ("steam.storage.clear", 5000)];

/// The user-activation window of `method`, if it needs one.
pub fn activation_window_ms(method: &str) -> Option<u64> {
    ACTIVATION_WINDOWS.iter().find(|(m, _)| *m == method).map(|(_, ms)| *ms)
}

/// `clipboard.write` is refused this long after a host Copy button was used (§5.3).
pub const CLIPBOARD_LOCKOUT_AFTER_HOST_COPY_MS: u64 = 60_000;

/// What counts as a user activation for `method` (§5.3): an accepted `ui.event` from any handler
/// except a slider or `textField` `onChange` and `onIndexChange`, a `link.open`, and for
/// `steam.apps.launch` and `ui.navigate` also a `command.run` or `menu.run`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation<'a> {
    /// A `ui.event` for a handler prop of a node type (`"slider"`, `"onChange"`).
    UiEvent {
        /// Node type the handler belongs to.
        node_type: &'a str,
        /// Handler prop (`onClick`, `onChange`, … or `actions` for an action handler).
        prop: &'a str,
    },
    /// A `link.open` (§8.2).
    LinkOpen,
    /// A `command.run` or `menu.run`.
    CommandOrMenu,
}

impl Activation<'_> {
    /// Does this user action count as an activation for `method`?
    pub fn counts_for(&self, method: &str) -> bool {
        match *self {
            Activation::UiEvent { node_type, prop } => {
                !(prop == "onIndexChange" || (prop == "onChange" && matches!(node_type, "slider" | "textField")))
            }
            Activation::LinkOpen => true,
            Activation::CommandOrMenu => matches!(method, "steam.apps.launch" | "ui.navigate"),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Events (§5.2)
// ---------------------------------------------------------------------------------------------

/// One host event (§5.2 table).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventSpec {
    /// Event name.
    pub name: &'static str,
    /// Permission needed to receive it; `None` = anyone.
    pub permission: Option<Permission>,
    /// The event needs L2 declared (§3.3: `gamePage.opened`).
    pub needs_l2: bool,
}

const fn ev(name: &'static str, permission: Option<Permission>) -> EventSpec {
    EventSpec { name, permission, needs_l2: false }
}

/// Every event of §5.2 and the permission needed to receive it.
pub const EVENTS: &[EventSpec] = &[
    ev("app.started", Some(P::SteamAppsRead)),
    ev("app.stopped", Some(P::SteamAppsRead)),
    EventSpec { name: "gamePage.opened", permission: Some(P::SteamAppsRead), needs_l2: true },
    ev("session.resume", None),
    ev("session.suspend", None),
    ev("overlay.shown", None),
    ev("overlay.hidden", None),
    ev("battery.changed", Some(P::SystemInfo)),
    ev("power.ac", Some(P::SystemInfo)),
    ev("steam.apps.running", Some(P::SteamAppsRead)),
    ev("hardware.changed", Some(P::SystemInfo)),
];

/// Shim events that never reach plugins (§5.2, §7.1): `gamePage.closed` clears hostd's
/// game-page focus; `steam.suspend` and `steam.resume` feed health and re-injection.
pub const HOST_INTERNAL_EVENTS: &[&str] = &["gamePage.closed", "steam.suspend", "steam.resume"];

/// An event name that is not in [`EVENTS`]. Maps to [`ErrorCode::Einval`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown event `{0}`")]
pub struct UnknownEvent(pub String);

/// Look up an event.
pub fn event_spec(event: &str) -> Result<&'static EventSpec, UnknownEvent> {
    EVENTS.iter().find(|e| e.name == event).ok_or_else(|| UnknownEvent(event.to_owned()))
}

/// The permission needed to receive `event`.
pub fn event_required_permission(event: &str) -> Result<Option<Permission>, UnknownEvent> {
    event_spec(event).map(|e| e.permission)
}

/// `events.subscribe {names}` gate (§5.3): an unknown name → `EINVAL`; a name whose permission is
/// not granted, or `gamePage.opened` without L2 declared → `EPERM`. On any error the caller keeps
/// the subscription set unchanged.
pub fn check_subscribe(names: &[String], granted: &[Permission], declared: LayerSet) -> Result<(), Denied> {
    for n in names {
        event_spec(n).map_err(|e| Denied::UnknownEvent(e.0))?;
    }
    for n in names {
        let spec = event_spec(n).map_err(|e| Denied::UnknownEvent(e.0))?;
        if let Some(p) = spec.permission {
            if !granted.contains(&p) {
                return Err(Denied::NotGranted { method: n.clone(), permission: p });
            }
        }
        if spec.needs_l2 && !declared.contains(Layer::L2) {
            return Err(Denied::LayerNotDeclared { method: n.clone(), layer: Layer::L2 });
        }
    }
    Ok(())
}

/// May an event reach a plugin? Only while its permission is granted and the name is in the
/// effective set (manifest `events` ∪ runtime subscription, §5.2).
pub fn event_deliverable(event: &str, granted: &[Permission], manifest_events: &[String], subscribed: &[String]) -> bool {
    let Ok(spec) = event_spec(event) else { return false };
    spec.permission.is_none_or(|p| granted.contains(&p))
        && (manifest_events.iter().any(|e| e == event) || subscribed.iter().any(|e| e == event))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn spec_section(title: &str) -> String {
        let spec = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/spec/SPEC.md")).expect("SPEC.md readable");
        let start = spec.find(title).unwrap_or_else(|| panic!("{title} in SPEC.md"));
        let rest = &spec[start + title.len()..];
        let end = rest.find("\n### ").or_else(|| rest.find("\n## ")).unwrap_or(rest.len());
        rest[..end].to_owned()
    }

    /// Method names in the first code block of §5.3: each `;`-separated entry starts with one.
    fn spec_methods() -> Vec<String> {
        let section = spec_section("### 5.3 Broker methods");
        let block = section.split("```").nth(1).expect("code block in §5.3");
        let mut out = Vec::new();
        for line in block.lines().filter(|l| !l.trim().is_empty()) {
            for entry in line.split(" ; ") {
                let name = entry.split_whitespace().next().unwrap();
                assert!(name.chars().all(|c| c.is_ascii_alphabetic() || c == '.'), "unexpected token `{name}` in §5.3");
                out.push(name.to_owned());
            }
        }
        out
    }

    #[test]
    fn table_matches_spec_method_list_exactly() {
        let ours: Vec<&str> = METHODS.iter().map(|s| s.name).collect();
        let spec = spec_methods();
        assert_eq!(ours, spec, "caps::METHODS must list §5.3 methods in order");
        let unique: BTreeSet<_> = ours.iter().collect();
        assert_eq!(unique.len(), ours.len(), "duplicate method");
    }

    #[test]
    fn every_permission_but_shortcuts_allows_some_method() {
        for &p in Permission::ALL {
            let methods: Vec<_> = methods_for(p).collect();
            assert_eq!(methods.is_empty(), p == Permission::SteamShortcutsRead, "{p}: {methods:?}");
            for name in methods {
                assert_eq!(method_layer(name).unwrap(), Some(p.layer()), "{name}");
            }
        }
    }

    /// Code spans of the "Methods it allows" column of one §3.3 row, expanded (`a.b/c` → `a.b`,
    /// `a.c`); spans that are not method names are skipped.
    fn column_methods(col: &str) -> BTreeSet<String> {
        let mut expected = BTreeSet::new();
        for code in col.split('`').skip(1).step_by(2) {
            let mut parts = code.split('/');
            let first = parts.next().unwrap();
            let Some((stem, last)) = first.rsplit_once('.') else {
                expected.insert(first.to_owned());
                continue;
            };
            expected.insert(format!("{stem}.{last}"));
            for sib in parts {
                expected.insert(format!("{stem}.{sib}"));
            }
        }
        expected
    }

    #[test]
    fn permission_column_matches_spec_table() {
        let section = spec_section("### 3.3 Permissions (v1)");
        let mut none_row = None;
        for line in section.lines() {
            if line.starts_with("| (none needed)") {
                none_row = Some(line.to_owned());
            }
            let Some(rest) = line.strip_prefix("| `") else { continue };
            let perm: Permission = rest.split('`').next().unwrap().parse().unwrap();
            let col = line.split('|').nth(2).unwrap();
            let ours: BTreeSet<String> = methods_for(perm).map(str::to_owned).collect();
            assert_eq!(ours, column_methods(col), "{perm}");
        }
        // The first row: the protocol messages `log` and `timers` plus every method without a
        // permission.
        let none_row = none_row.expect("(none needed) row");
        let mut ours: BTreeSet<String> = METHODS.iter().filter(|s| s.permission.is_none()).map(|s| s.name.to_owned()).collect();
        ours.insert("log".into());
        ours.insert("timers".into());
        assert_eq!(column_methods(none_row.split('|').nth(2).unwrap()), ours);
    }

    #[test]
    fn always_allowed_methods() {
        for name in ["plugin.info", "plugin.asset.read", "settings.get", "events.subscribe", "ui.refresh", "ui.modal.open"] {
            assert_eq!(required_permission(name), Ok(None), "{name}");
            assert!(authorize(name, &[], LayerSet::EMPTY).is_ok());
        }
        assert_eq!(required_permission("storage.get"), Ok(Some(Permission::Storage)));
        assert_eq!(required_permission("ui.openUrl"), Ok(Some(Permission::UiOpenUrl)));
        assert_eq!(required_permission("nope"), Err(UnknownMethod("nope".into())));
        assert_eq!(method_layer("steam.call"), Ok(Some(Layer::L2)));
        assert_eq!(method_layer("steam.apps.launchOptions.get"), Ok(Some(Layer::L2)));
        assert_eq!(method_layer("steam.apps.current"), Ok(Some(Layer::L0)));
    }

    #[test]
    fn authorize_fails_closed() {
        let l1 = LayerSet::of(&[Layer::L1]);
        let e = authorize("storage.get", &[], l1).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Eperm);
        assert!(authorize("storage.get", &[Permission::Storage], l1).is_ok());
        let e = authorize("storage.get", &[Permission::Storage], LayerSet::EMPTY).unwrap_err();
        assert!(matches!(e, Denied::LayerNotDeclared { layer: Layer::L1, .. }));
        let e = authorize("system.exec", Permission::ALL, LayerSet::of(&Layer::ALL)).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Einval);
        let e = authorize("steam.call", &[Permission::SteamShim], l1).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Eperm);
    }

    #[test]
    fn limits_and_activation() {
        let shim: Vec<_> = rate_limits("steam.store.get").collect();
        assert_eq!(shim.len(), 1);
        assert!(shim[0].shared && shim[0].max == 10 && shim[0].per_ms == 1000);
        assert_eq!(rate_limits("toasts.show").count(), 2);
        assert_eq!(rate_limits("system.chargeLimit.set").count(), 2);
        assert_eq!(in_flight_limits("net.fetch").next().unwrap().max, 8);
        assert_eq!(in_flight_limits("system.cpuBoost.set").next().unwrap().max, 1);
        assert!(rate_limits("ui.refresh").all(|l| l.per_instance));
        for m in ["ui.modal.open", "ui.confirm", "ui.details"] {
            let l: Vec<_> = rate_limits(m).collect();
            assert!(l.len() == 1 && !l[0].shared && l[0].max == 2 && l[0].per_ms == 1000, "{m}");
        }
        for l in RATE_LIMITS {
            for m in l.methods {
                assert!(method_spec(m).is_ok(), "{m}");
            }
        }
        for l in IN_FLIGHT_LIMITS {
            for m in l.methods {
                assert!(method_spec(m).is_ok(), "{m}");
            }
        }
        assert_eq!(activation_window_ms("steam.apps.launch"), Some(5000));
        assert_eq!(activation_window_ms("clipboard.write"), Some(2000));
        // Phase D: a navigation that opens a route or a Steam page needs one too (§5.6).
        assert_eq!(activation_window_ms("ui.navigate"), Some(2000));
        assert_eq!(activation_window_ms("storage.get"), None);
        let click = Activation::UiEvent { node_type: "button", prop: "onClick" };
        assert!(click.counts_for("ui.navigate") && Activation::CommandOrMenu.counts_for("ui.navigate"));
        assert!(click.counts_for("clipboard.write"));
        assert!(!Activation::UiEvent { node_type: "slider", prop: "onChange" }.counts_for("ui.openUrl"));
        assert!(!Activation::UiEvent { node_type: "textField", prop: "onChange" }.counts_for("ui.openUrl"));
        assert!(Activation::UiEvent { node_type: "textField", prop: "onSubmit" }.counts_for("ui.openUrl"));
        assert!(Activation::UiEvent { node_type: "toggle", prop: "onChange" }.counts_for("ui.openUrl"));
        assert!(!Activation::UiEvent { node_type: "mediaGallery", prop: "onIndexChange" }.counts_for("ui.openUrl"));
        assert!(Activation::CommandOrMenu.counts_for("steam.apps.launch"));
        assert!(!Activation::CommandOrMenu.counts_for("clipboard.write"));
        assert!(Activation::LinkOpen.counts_for("ui.openUrl"));
    }

    #[test]
    fn events_match_spec_list_and_table() {
        let section = spec_section("### 5.2 Runtime protocol");
        let start = section.find("\nEvents (`event.name`)").expect("events line");
        let list = section[start..].split("(payloads").next().unwrap();
        let names: Vec<&str> = list.split('`').skip(1).step_by(2).filter(|n| *n != "event.name").collect();
        let ours: Vec<&str> = EVENTS.iter().map(|e| e.name).collect();
        assert_eq!(ours, names);
        // | Event | Payload | Permission | Source |
        let mut rows = Vec::new();
        for line in section.lines().filter(|l| l.starts_with("| `")) {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            let name = cells[1].trim_matches('`');
            let perm = match cells[3] {
                "none" => None,
                p => Some(Permission::from_name(p).unwrap_or_else(|| panic!("{name}: permission `{p}`"))),
            };
            let needs_l2 = cells[4].contains("needs L2 declared");
            rows.push(EventSpec {
                name: EVENTS.iter().find(|e| e.name == name).map(|e| e.name).unwrap_or("?"),
                permission: perm,
                needs_l2,
            });
        }
        assert_eq!(rows, EVENTS);
        assert_eq!(event_required_permission("battery.changed"), Ok(Some(Permission::SystemInfo)));
        assert_eq!(event_required_permission("overlay.shown"), Ok(None));
        assert!(event_required_permission("app.crashed").is_err());
        assert!(event_required_permission("steam.suspend").is_err(), "host-internal");
        // WIDENS matches the §3.3 "adds … results" rows, and names real methods.
        let spec = include_str!("../../../docs/spec/SPEC.md");
        let s33 = &spec[spec.find("### 3.3 Permissions").unwrap()..spec.find("### 3.4").unwrap()];
        for w in WIDENS {
            let row = s33.lines().find(|l| l.starts_with(&format!("| `{}` |", w.permission))).unwrap();
            assert!(row.contains(&format!("adds {}", w.adds)), "{}: {row}", w.permission);
            for m in w.methods {
                assert!(method_spec(m).is_ok() && row.contains(m), "{m}");
            }
        }
        let adds_rows =
            s33.lines().filter(|l| l.starts_with("| `") && (l.contains("; adds ") || l.contains("none of its own: adds"))).count();
        assert_eq!(adds_rows, WIDENS.len(), "every widening row is in WIDENS");
        assert_eq!(widened_by(Permission::SteamShortcutsRead), ["steam.apps.list", "steam.apps.details"]);
        assert!(widened_by(Permission::Storage).is_empty());
    }

    #[test]
    fn subscribe_rules() {
        let read = [Permission::SteamAppsRead];
        let l0 = LayerSet::of(&[Layer::L0]);
        let l02 = LayerSet::of(&[Layer::L0, Layer::L2]);
        assert!(check_subscribe(&["app.started".into(), "session.resume".into()], &read, l0).is_ok());
        assert!(check_subscribe(&[], &[], LayerSet::EMPTY).is_ok());
        let e = check_subscribe(&["gamePage.opened".into()], &read, l0).unwrap_err();
        assert!(matches!(e, Denied::LayerNotDeclared { layer: Layer::L2, .. }));
        assert!(check_subscribe(&["gamePage.opened".into()], &read, l02).is_ok());
        let e = check_subscribe(&["battery.changed".into()], &read, l0).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Eperm);
        // An unknown name is EINVAL even after a name that would be EPERM.
        let e = check_subscribe(&["battery.changed".into(), "nope".into()], &read, l0).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Einval);
        assert!(event_deliverable("app.started", &read, &["app.started".into()], &[]));
        assert!(!event_deliverable("app.started", &[], &["app.started".into()], &[]));
        assert!(!event_deliverable("app.stopped", &read, &["app.started".into()], &[]));
        assert!(event_deliverable("overlay.shown", &[], &[], &["overlay.shown".into()]));
    }
}
