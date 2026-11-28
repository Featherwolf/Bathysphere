// SPDX-License-Identifier: GPL-2.0-or-later
//! The pushes M4 owns, from bus events (§8.2). Owner: M4.
//!
//! | event | push |
//! |---|---|
//! | `PluginsChanged`, `PluginStateChanged`, `ShimCallsSuspended` | `plugins.changed {}` |
//! | `HealthChanged` (also the media worker's state), `SettingChanged` (renderers re-read settings with health), `FocusChanged` (`health.focusAppid`) | `health.changed {}` |
//! | `HardwareStateChanged {knob}` | `hardware.changed {knob}` |
//! | `ConsentResolved {consentId, accepted}` | `consent.resolved {consentId, accepted}`, at once, to trusted clients (they got the `consent.request`) and to the connection whose op created it |
//!
//! `plugins.changed` and `health.changed` carry no data, so a burst is coalesced into one push
//! after [`COALESCE`]. A lagging subscription sends both (state may have changed unseen).
//! Delivery goes through [`crate::clients::ClientHub::broadcast`]: only connections that said
//! `hello`, by class (nothing to unpaired LAN connections, never the shim).

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;
use tokio::time::Instant;

use bathys_proto::api::{push_names, ConsentResolvedPush, HardwareChangedPush, Push};
use bathys_proto::hardware::Knob;
use bathys_proto::rpc::broker::Empty;

use super::server::ApiState;
use crate::events::{Event, Received};
use crate::types::ClientClass;

/// Bursts of `plugins.changed` / `health.changed` within this become one push.
pub const COALESCE: Duration = Duration::from_millis(50);

/// Forward bus events as pushes until `stop`.
pub async fn run(state: Arc<ApiState>, mut stop: watch::Receiver<bool>) {
    let mut sub = state.ctx.subscribe("api-pushes");
    let mut plugins = false;
    let mut health = false;
    let mut knobs: BTreeSet<Knob> = BTreeSet::new();
    let mut due: Option<Instant> = None;
    loop {
        let flush = async {
            match due {
                Some(t) => tokio::time::sleep_until(t).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            e = sub.recv() => {
                match e {
                    Some(Received::Event(ev)) => match ev {
                        Event::PluginsChanged | Event::PluginStateChanged { .. } | Event::ShimCallsSuspended { .. } => plugins = true,
                        Event::HealthChanged | Event::SettingChanged { .. } | Event::FocusChanged { .. } => health = true,
                        Event::HardwareStateChanged { knob } => {
                            knobs.insert(knob);
                        }
                        Event::ConsentResolved { consent_id, accepted } => {
                            consent_resolved(&state, consent_id, accepted);
                            continue;
                        }
                        _ => continue,
                    },
                    Some(Received::Lagged { .. }) => {
                        plugins = true;
                        health = true;
                    }
                    None => return,
                }
                if due.is_none() {
                    due = Some(Instant::now() + COALESCE);
                }
            }
            _ = flush => {
                due = None;
                let hub = state.ctx.clients();
                if std::mem::take(&mut plugins) {
                    hub.broadcast(&Push::new(push_names::PLUGINS_CHANGED, &Empty {}));
                }
                if std::mem::take(&mut health) {
                    hub.broadcast(&Push::new(push_names::HEALTH_CHANGED, &Empty {}));
                }
                for knob in std::mem::take(&mut knobs) {
                    hub.broadcast(&Push::new(push_names::HARDWARE_CHANGED, &HardwareChangedPush { knob }));
                }
            }
            _ = stop.changed() => return,
        }
    }
}

/// `consent.resolved` (§8.2): to every trusted client (they got the `consent.request`) and to
/// the connection whose `install.start`, `update.apply` or `plugin.rollback` created it.
fn consent_resolved(state: &ApiState, consent_id: String, accepted: bool) {
    let origin = state.take_consent_origin(&consent_id);
    let push = Push::new(push_names::CONSENT_RESOLVED, &ConsentResolvedPush { consent_id, accepted });
    state
        .ctx
        .clients()
        .broadcast_where(&push, |c| c.class == Some(ClientClass::Trusted) || Some(c.conn) == origin);
}
