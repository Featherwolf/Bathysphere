// SPDX-License-Identifier: GPL-2.0-or-later
//! The connection registry and push router (architect-owned).
//!
//! Every connection that can receive pushes registers here: M4 registers each API WebSocket
//! (unix socket or TCP) at accept, M3 registers each shim injection as the L3 renderer. Every
//! module that pushes (M1 trees and modals, M2 dialogs and toasts, M4 `plugins.changed`,
//! `health.changed`, `consent.request`, M5 `hardware.changed` and hardware confirms) goes
//! through [`ClientHub`], so no module needs to know how another module's connections work.
//!
//! Delivery rules:
//! - [`ClientHub::broadcast`] reaches API connections that said `hello` and may receive the
//!   push by class (`push_names::receivable`: `consent.request` and `doctor.progress` only to
//!   trusted clients, nothing to unpaired LAN connections). The shim never gets broadcasts.
//! - [`ClientHub::send`] reaches exactly one connection (dialogs, modals and trees go only to
//!   the connections that show the surface, §5.3, §8.2); the sender decides who.
//! - A sink returns `false` when its connection is gone or its queue is full; the hub then
//!   unregisters it, which emits [`Event::ConnectionClosed`]. Pushes are never retried. shim-l3's
//!   sink may instead refuse a push a plugin caused, over that plugin's share of its queue
//!   ([`Offer::Refused`], §7.1): the push is dropped and the connection stays.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use bathys_proto::api::{push_names, Push};

use crate::events::{Event, EventBus};
use crate::types::{AppId, ClientClass, ClientInfo, ClientKind, ConnId, Endpoint, PluginId, Surface};

/// Where pushes for one connection go. Implemented by M4 (a bounded queue drained by the
/// WebSocket writer) and M3 (the shim's `Runtime.callFunctionOn` sender).
pub trait ClientSink: Send + Sync + fmt::Debug {
    /// Queue `push` for the connection without blocking. `false` = the connection is gone or
    /// cannot keep up; the hub unregisters it.
    fn send(&self, push: &Push) -> bool;

    /// [`ClientSink::send`], telling apart a push refused for its plugin's share of the queue, and one that took the
    /// place of a queued one.
    fn offer(&self, push: &Push) -> Offer {
        if self.send(push) {
            Offer::Queued
        } else {
            Offer::Gone
        }
    }

    /// Drop what is still queued for a surface instance or modal of `plugin` that closed (shim-l3, §7.1).
    fn forget(&self, plugin: &PluginId, surface: Surface, id: &str, inst: Option<u64>) {
        let _ = (plugin, surface, id, inst);
    }
}

/// What became of a push offered to a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Offer {
    /// Queued.
    Queued,
    /// Put in place of a queued one for the same target, which never reached the connection.
    Replaced,
    /// Dropped: the connection holds as many of the plugin's pushes as it takes; it stays.
    Refused,
    /// The connection is gone or cannot keep up: the hub unregisters it.
    Gone,
}

#[derive(Debug)]
struct Entry {
    info: ClientInfo,
    sink: Arc<dyn ClientSink>,
}

/// The registry.
#[derive(Debug)]
pub struct ClientHub {
    next: AtomicU64,
    conns: Mutex<BTreeMap<ConnId, Entry>>,
    bus: EventBus,
}

impl ClientHub {
    /// An empty hub that reports closures on `bus`.
    pub fn new(bus: EventBus) -> ClientHub {
        ClientHub { next: AtomicU64::new(1), conns: Mutex::new(BTreeMap::new()), bus }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<ConnId, Entry>> {
        self.conns.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Register a connection. `class` is the §8.2 access class (`None` for the shim); `kind`
    /// is set later by [`ClientHub::set_hello`].
    pub fn register(&self, endpoint: Endpoint, class: Option<ClientClass>, sink: Arc<dyn ClientSink>) -> ConnId {
        let conn = ConnId(self.next.fetch_add(1, Ordering::Relaxed));
        let info = ClientInfo { conn, endpoint, class, kind: None, home_appid: None };
        self.lock().insert(conn, Entry { info, sink });
        conn
    }

    /// Record `hello {client, homeAppid?}` (after `api::check_access`), and the class it
    /// results in (a unix-socket `cli`, `overlay` or `home` client becomes trusted).
    pub fn set_hello(&self, conn: ConnId, kind: ClientKind, class: ClientClass, home_appid: Option<AppId>) {
        if let Some(e) = self.lock().get_mut(&conn) {
            e.info.kind = Some(kind);
            e.info.class = Some(class);
            e.info.home_appid = home_appid;
        }
    }

    /// Remove a connection and emit [`Event::ConnectionClosed`] (once).
    pub fn unregister(&self, conn: ConnId) {
        if self.lock().remove(&conn).is_some() {
            self.bus.emit(Event::ConnectionClosed { conn });
        }
    }

    /// What is known about `conn` (`None` once it is gone).
    pub fn info(&self, conn: ConnId) -> Option<ClientInfo> {
        self.lock().get(&conn).map(|e| e.info.clone())
    }

    /// Every connection.
    pub fn list(&self) -> Vec<ClientInfo> {
        self.lock().values().map(|e| e.info.clone()).collect()
    }

    /// Send to one connection; `false` if it is gone (and then unregistered).
    pub fn send(&self, conn: ConnId, push: &Push) -> bool {
        self.offer(conn, push) != Offer::Gone
    }

    /// [`ClientSink::forget`] on `conn`.
    pub fn forget(&self, conn: ConnId, plugin: &PluginId, surface: Surface, id: &str, inst: Option<u64>) {
        let sink = self.lock().get(&conn).map(|e| e.sink.clone());
        if let Some(sink) = sink {
            sink.forget(plugin, surface, id, inst);
        }
    }

    /// [`ClientHub::send`], telling apart a push its connection refused for its plugin's share.
    pub fn offer(&self, conn: ConnId, push: &Push) -> Offer {
        let sink = self.lock().get(&conn).map(|e| e.sink.clone());
        let Some(sink) = sink else { return Offer::Gone };
        let offer = sink.offer(push);
        if offer == Offer::Gone {
            self.unregister(conn);
        }
        offer
    }

    /// Send to every API connection that said hello and may receive `push.ev` by class.
    pub fn broadcast(&self, push: &Push) {
        self.broadcast_where(push, |_| true);
    }

    /// [`ClientHub::broadcast`] restricted to connections for which `filter` is true.
    pub fn broadcast_where(&self, push: &Push, filter: impl Fn(&ClientInfo) -> bool) {
        let targets: Vec<(ConnId, Arc<dyn ClientSink>)> = self
            .lock()
            .values()
            .filter(|e| e.info.kind.is_some())
            .filter(|e| e.info.class.is_some_and(|c| push_names::receivable(&push.ev, c)))
            .filter(|e| filter(&e.info))
            .map(|e| (e.info.conn, e.sink.clone()))
            .collect();
        for (conn, sink) in targets {
            if !sink.send(push) {
                self.unregister(conn);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Received;

    #[derive(Debug, Default)]
    struct Recorder {
        got: Mutex<Vec<String>>,
        refuse: bool,
    }

    impl ClientSink for Recorder {
        fn send(&self, push: &Push) -> bool {
            self.got.lock().unwrap().push(push.ev.clone());
            !self.refuse
        }
    }

    fn push(ev: &str) -> Push {
        Push { ev: ev.into(), p: serde_json::json!({}) }
    }

    #[tokio::test]
    async fn broadcast_respects_hello_and_class() {
        let bus = EventBus::new();
        let mut events = bus.subscribe("test");
        let hub = ClientHub::new(bus);
        let trusted = Arc::new(Recorder::default());
        let web = Arc::new(Recorder::default());
        let silent = Arc::new(Recorder::default());
        let shim = Arc::new(Recorder::default());
        let t = hub.register(Endpoint::Unix { uid: 1, pid: None }, Some(ClientClass::Local), trusted.clone());
        hub.set_hello(t, ClientKind::Home, ClientClass::Trusted, None);
        let w = hub.register(Endpoint::Loopback, Some(ClientClass::Local), web.clone());
        hub.set_hello(w, ClientKind::Web, ClientClass::Local, None);
        let _ = hub.register(Endpoint::Loopback, Some(ClientClass::Local), silent.clone());
        let _ = hub.register(Endpoint::Shim { injection: 1 }, None, shim.clone());

        hub.broadcast(&push(push_names::PLUGINS_CHANGED));
        hub.broadcast(&push(push_names::CONSENT_REQUEST));
        assert_eq!(*trusted.got.lock().unwrap(), vec!["plugins.changed", "consent.request"]);
        assert_eq!(*web.got.lock().unwrap(), vec!["plugins.changed"]);
        assert!(silent.got.lock().unwrap().is_empty(), "no pushes before hello");
        assert!(shim.got.lock().unwrap().is_empty(), "the shim gets no broadcasts");

        hub.unregister(w);
        assert_eq!(events.recv().await, Some(Received::Event(Event::ConnectionClosed { conn: w })));
        hub.unregister(w);
        assert!(events.try_recv().is_none(), "closed only once");
    }

    #[tokio::test]
    async fn refusing_sink_is_unregistered() {
        let bus = EventBus::new();
        let hub = ClientHub::new(bus);
        let bad = Arc::new(Recorder { refuse: true, ..Default::default() });
        let c = hub.register(Endpoint::Loopback, Some(ClientClass::Local), bad);
        hub.set_hello(c, ClientKind::Web, ClientClass::Local, None);
        assert!(!hub.send(c, &push(push_names::TOAST)));
        assert!(hub.info(c).is_none());
    }
}
