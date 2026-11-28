// SPDX-License-Identifier: GPL-2.0-or-later
//! The internal event bus (architect-owned).
//!
//! A `tokio::sync::broadcast` channel of [`Event`]s ([`EventBus`]) carries *notifications*:
//! something happened, every interested module reacts on its own. Commands that need an answer
//! or an ordering guarantee (stop this plugin before its leases are released, open this surface)
//! are direct trait calls on [`crate::Services`], never bus events.
//!
//! Rules (ARCHITECTURE.md "Event bus"):
//! - Publish with [`EventBus::emit`]; it never blocks and never fails (no receivers is fine).
//! - Each subscriber runs its own task and must keep up: the channel holds
//!   [`EVENT_CAPACITY`] events, and a receiver that falls further behind gets
//!   `RecvError::Lagged`, which it must log at `error` and treat as "state may be stale"
//!   (re-read whatever it caches). [`EventBus::subscribe`] returns a [`Subscription`] that does
//!   this logging for you.
//! - Events carry ids and small values only, never broker params, results, tree contents or
//!   secrets (§4).

use tokio::sync::broadcast;

use bathys_proto::hardware::Knob;
use bathys_proto::rpc::HostEvent;
use serde_json::{Map, Value};

use crate::types::{AppId, ConnId, DeactivateReason, FocusCtx, PluginId};

/// Events kept for slow subscribers before they lag.
pub const EVENT_CAPACITY: usize = 1024;

/// What puts host UI over the game (§5.3 `display.look.set`: the active look is suspended while
/// Home or the overlay has focus or a consent prompt or host dialog is shown). Producers report
/// their own source with [`crate::ctx::HostCtx::set_host_ui`]; the context combines them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum HostUiSource {
    /// Home's shortcut is gamescope's focused app (M3).
    Home,
    /// The overlay window is shown (M4).
    Overlay,
    /// A consent prompt is pending (M4).
    Consent,
    /// A host dialog is open (M2).
    Dialog,
}

/// Something that happened inside hostd.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    // --- settings and state (producer: ctx) ---------------------------------------------
    /// A host setting changed (dotted key of `HostSettings::KEYS`). Emitted once per key whose
    /// value changed, after `state.json` was written. Consumers: M3 (`layers.*`: inject or
    /// remove the shim), M4 (`web.enabled`, `remote.enabled`: bind or close TCP within 1 s;
    /// `overlay.chord`), M1 (`layers.*`: plugin layer flags).
    SettingChanged {
        /// The dotted key.
        key: String,
    },
    /// A plugin setting changed (`plugin.settings.set`, `ui.setting`), after it was persisted.
    /// Consumer: M1 sends `settings.changed {key, value, settings}` to a running sandbox; M2
    /// re-reads `when` toggles for `net.fetch`.
    PluginSettingChanged {
        /// Plugin.
        plugin: PluginId,
        /// Setting key.
        key: String,
        /// New value.
        value: Value,
        /// Every setting of the plugin after the change (defaults filled in).
        settings: Map<String, Value>,
    },

    // --- registry and lifecycle (producers: M4 registry, M1 supervisor) -------------------
    /// The installed set, a version, the enabled set or a grant changed. Consumers: M4 pushes
    /// `plugins.changed {}`; M3 recomputes `l3.mounts`; M1 re-reads plugin contexts.
    PluginsChanged,
    /// A plugin's runtime state changed (running, stopped, crashed, suspended). Consumer: M4
    /// pushes `plugins.changed {}`.
    PluginStateChanged {
        /// Plugin.
        plugin: PluginId,
    },
    /// A plugin stopped being active for `reason` after the supervisor stopped its sandbox.
    /// Producer: M4 registry (disable, uninstall, revoke, replace, permission loss) and M1
    /// (crash suspension). Consumers: M5 ends the plugin's leases and restores knobs (§4), M5
    /// clears its look, M2 drops its dialogs and activation state, M3 drops its shim
    /// suspensions on uninstall.
    PluginDeactivated {
        /// Plugin.
        plugin: PluginId,
        /// Why.
        reason: DeactivateReason,
    },
    /// The crash breaker (§4) suspended `steam.call`/`steam.store.get` for a plugin.
    /// Producer: M3. Consumer: M4 (`plugins.changed`).
    ShimCallsSuspended {
        /// Plugin.
        plugin: PluginId,
    },

    // --- plugin events (producers: M3 app/route events, M5 power/battery/logind/hardware,
    //     M4 overlay visibility) -------------------------------------------------------------
    /// A §5.2 event for plugins. Consumer: M1 delivers it to every plugin whose effective set
    /// contains it and whose permission is granted, starting stopped sandboxes for manifest
    /// `events` (§4). M5 also consumes app, power and resume events for its rules (§11.8).
    Plugin(HostEvent),

    // --- context (producers: M3; consumers: M1, M5) ---------------------------------------
    /// The set of running Steam apps changed (Home's shortcut never included, §8.3).
    RunningApps {
        /// Running app ids, sorted.
        appids: Vec<AppId>,
    },
    /// The `{appid?}` ctx of panels and Quick Access tabs changed (§5.2). M1 re-renders open
    /// instances after the 250 ms debounce.
    FocusChanged {
        /// The new ctx.
        ctx: FocusCtx,
    },
    /// Shim events `steam.suspend` / `steam.resume` (host-internal, §5.2, §7.1).
    SteamSuspended {
        /// `true` on `steam.suspend`, `false` on `steam.resume`.
        suspended: bool,
    },

    // --- UI state (producer: [`crate::ctx::HostCtx::set_host_ui`] only) ---------------------
    /// Host UI started or stopped covering the game: the aggregate of every
    /// [`HostUiSource`] (Home focused, the overlay shown, a consent prompt pending, a host
    /// dialog open). Emitted only when the aggregate changes, so one source going away never
    /// hides another's UI. Consumer: M5 suspends and restores the active look (§5.3
    /// `display.look.set`).
    HostUiShown {
        /// Host UI covers the game now.
        shown: bool,
    },
    /// A connection went away ([`crate::clients::ClientHub::unregister`]). Consumers: M1
    /// closes the instances only it had open; M2 resolves its dialogs as cancelled.
    ConnectionClosed {
        /// The connection.
        conn: ConnId,
    },

    // --- hardware (producer: M5) ----------------------------------------------------------
    /// A knob's `hardware.state` entry changed. Consumer: M4 pushes `hardware.changed {knob}`.
    HardwareStateChanged {
        /// Knob.
        knob: Knob,
    },

    // --- health (any producer) -------------------------------------------------------------
    /// Something in the `health` result changed. Consumer: M4 pushes `health.changed {}`.
    HealthChanged,

    // --- consent (producer: M4 registry) ---------------------------------------------------
    /// A pending consent request was answered, or withdrawn (replaced, expired, its plugin
    /// uninstalled or revoked). Consumer: M4 pushes `consent.resolved {consentId, accepted}`.
    ConsentResolved {
        /// The consent id.
        consent_id: String,
        /// The change was accepted and applied.
        accepted: bool,
    },
}

/// Sender side of the bus. Cheap to clone.
#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<Event>,
}

impl Default for EventBus {
    fn default() -> Self {
        EventBus::new()
    }
}

impl EventBus {
    /// A new bus with [`EVENT_CAPACITY`].
    pub fn new() -> EventBus {
        let (tx, _) = broadcast::channel(EVENT_CAPACITY);
        EventBus { tx }
    }

    /// Publish. Never blocks; an event with no subscribers is dropped.
    pub fn emit(&self, event: Event) {
        let _ = self.tx.send(event);
    }

    /// Subscribe from now on. `name` identifies the subscriber in lag reports.
    pub fn subscribe(&self, name: &'static str) -> Subscription {
        Subscription { rx: self.tx.subscribe(), name }
    }
}

/// One subscriber's receiver.
#[derive(Debug)]
pub struct Subscription {
    rx: broadcast::Receiver<Event>,
    name: &'static str,
}

/// What [`Subscription::recv`] returns.
#[derive(Debug, Clone, PartialEq)]
pub enum Received {
    /// The next event.
    Event(Event),
    /// The subscriber fell behind and `missed` events were lost: re-read cached state.
    Lagged {
        /// Lost events.
        missed: u64,
    },
}

impl Subscription {
    /// The next event, or `None` once the bus is gone (hostd is shutting down). A lag is
    /// logged at `error` and reported as [`Received::Lagged`].
    pub async fn recv(&mut self) -> Option<Received> {
        match self.rx.recv().await {
            Ok(e) => Some(Received::Event(e)),
            Err(broadcast::error::RecvError::Lagged(missed)) => {
                tracing::error!(subscriber = self.name, missed, "event bus subscriber lagged; state may be stale");
                Some(Received::Lagged { missed })
            }
            Err(broadcast::error::RecvError::Closed) => None,
        }
    }

    /// The next event without waiting (`None` when there is none right now or the bus is gone).
    pub fn try_recv(&mut self) -> Option<Received> {
        match self.rx.try_recv() {
            Ok(e) => Some(Received::Event(e)),
            Err(broadcast::error::TryRecvError::Lagged(missed)) => {
                tracing::error!(subscriber = self.name, missed, "event bus subscriber lagged; state may be stale");
                Some(Received::Lagged { missed })
            }
            Err(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn emit_reaches_every_subscriber() {
        let bus = EventBus::new();
        let mut a = bus.subscribe("a");
        let mut b = bus.subscribe("b");
        bus.emit(Event::PluginsChanged);
        assert_eq!(a.recv().await, Some(Received::Event(Event::PluginsChanged)));
        assert_eq!(b.recv().await, Some(Received::Event(Event::PluginsChanged)));
    }

    #[tokio::test]
    async fn lag_is_reported_not_hidden() {
        let bus = EventBus::new();
        let mut s = bus.subscribe("slow");
        for _ in 0..EVENT_CAPACITY + 5 {
            bus.emit(Event::HealthChanged);
        }
        assert_eq!(s.recv().await, Some(Received::Lagged { missed: 5 }));
        assert_eq!(s.recv().await, Some(Received::Event(Event::HealthChanged)));
    }

    #[test]
    fn emit_without_subscribers_is_fine() {
        EventBus::new().emit(Event::PluginsChanged);
    }
}
