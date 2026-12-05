// SPDX-License-Identifier: GPL-2.0-or-later
//! Plugin registrations of reviewed `Register*` methods (§7.2). `steam.call` of a `register` entry gives the plugin
//! a new handle and asks the shim to register for it (`shim.register`); the shim keeps one Steam registration per
//! method and arguments, shared with its own, and sends each callback once for every handle that shares it
//! (`shim.callback`). hostd hands it to the run that registered as the invoke `steam.callback`, at most
//! [`STEAM_CALLBACKS_PER_SECOND`] a second per plugin; the rest wait in order, at most [`STEAM_CALLBACKS_QUEUED`] per
//! plugin (the oldest go first). `steam.unregister` ends one handle and its waiting callbacks, the end of a run ends
//! all of its own, and a new injection gets every live handle again.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;

use bathys_proto::rpc::broker::limits::{STEAM_CALLBACKS_PER_SECOND, STEAM_CALLBACKS_QUEUED, STEAM_REGISTRATIONS_MAX};

use crate::types::{rpc_err, ErrorCode, PluginId, RpcResult, RunId};

const SECOND: Duration = Duration::from_secs(1);

/// One plugin registration.
#[derive(Debug, Clone, PartialEq)]
pub struct Reg {
    /// The plugin that registered.
    pub plugin: PluginId,
    /// Its run that registered (the registration ends with it).
    pub run: RunId,
    /// The `Register*` method.
    pub method: String,
    /// Its arguments before the callback.
    pub args: Vec<Value>,
}

/// A callback to deliver: the handle, its registration and Steam's arguments.
pub type Delivery = (u64, Reg, Vec<Value>);

/// The live registrations, by handle, and the callbacks waiting for their plugin's rate.
#[derive(Debug, Default)]
pub struct Registrations {
    last: u64,
    regs: BTreeMap<u64, Reg>,
    sent: HashMap<PluginId, VecDeque<Instant>>,
    waiting: HashMap<PluginId, VecDeque<(u64, Vec<Value>)>>,
    wake: Option<Instant>,
}

impl Registrations {
    /// A new handle for `reg`; `EQUOTA` when its plugin holds [`STEAM_REGISTRATIONS_MAX`] already.
    pub fn add(&mut self, reg: Reg) -> RpcResult<u64> {
        if self.regs.values().filter(|r| r.plugin == reg.plugin).count() >= STEAM_REGISTRATIONS_MAX {
            return Err(rpc_err(
                ErrorCode::Equota,
                format!("a plugin holds at most {STEAM_REGISTRATIONS_MAX} registrations"),
            ));
        }
        self.last += 1;
        self.regs.insert(self.last, reg);
        Ok(self.last)
    }

    /// End `handle` and its waiting callbacks when `plugin` holds it; `true` when it did.
    pub fn remove(&mut self, plugin: &PluginId, handle: u64) -> bool {
        if !self.regs.get(&handle).is_some_and(|r| &r.plugin == plugin) {
            return false;
        }
        self.regs.remove(&handle);
        if let Some(q) = self.waiting.get_mut(plugin) {
            q.retain(|(h, _)| *h != handle);
        }
        true
    }

    /// End every handle of `plugin`'s run `run` and the plugin's waiting callbacks; returns the handles.
    pub fn end_run(&mut self, plugin: &PluginId, run: RunId) -> Vec<u64> {
        let gone: Vec<u64> =
            self.regs.iter().filter(|(_, r)| &r.plugin == plugin && r.run == run).map(|(h, _)| *h).collect();
        self.sent.remove(plugin);
        self.waiting.remove(plugin);
        gone.into_iter().filter(|h| self.regs.remove(h).is_some()).collect()
    }

    /// Every live registration (a new injection registers them again).
    pub fn all(&self) -> Vec<(u64, Reg)> {
        self.regs.iter().map(|(h, r)| (*h, r.clone())).collect()
    }

    /// A callback of `handles` with `args` waits for each live one (a handle that is not live is ignored).
    pub fn push(&mut self, handles: &[u64], args: &[Value]) {
        for h in handles {
            let Some(r) = self.regs.get(h) else { continue };
            let q = self.waiting.entry(r.plugin.clone()).or_default();
            if q.len() == STEAM_CALLBACKS_QUEUED {
                q.pop_front();
            }
            q.push_back((*h, args.to_vec()));
        }
    }

    /// The waiting callbacks due at `now`, each plugin's in order and within its rate; and when to look again, unless
    /// a wake-up already set comes at that time or before.
    pub fn due(&mut self, now: Instant) -> (Vec<Delivery>, Option<Instant>) {
        let (mut out, mut next) = (Vec::new(), None::<Instant>);
        let Self { regs, sent, waiting, .. } = self;
        for (plugin, q) in waiting.iter_mut() {
            let sent = sent.entry(plugin.clone()).or_default();
            while sent.front().is_some_and(|t| now.duration_since(*t) >= SECOND) {
                sent.pop_front();
            }
            while sent.len() < STEAM_CALLBACKS_PER_SECOND {
                let Some((h, args)) = q.pop_front() else { break };
                sent.push_back(now);
                out.extend(regs.get(&h).map(|r| (h, r.clone(), args)));
            }
            if let (false, Some(t)) = (q.is_empty(), sent.front()) {
                next = Some(next.map_or(*t + SECOND, |n| n.min(*t + SECOND)));
            }
        }
        waiting.retain(|_, q| !q.is_empty());
        let wake = next.filter(|n| !self.wake.is_some_and(|w| w > now && w <= *n));
        self.wake = wake.or(self.wake);
        (out, wake)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn reg(plugin: &str, run: u64) -> Reg {
        Reg {
            plugin: PluginId::new(plugin).unwrap(),
            run: RunId(run),
            method: "Apps.RegisterForX".into(),
            args: vec![json!(1)],
        }
    }

    #[test]
    fn handles_are_per_plugin_and_end_with_their_run() {
        let mut r = Registrations::default();
        let a = PluginId::new("io.example.reg.a").unwrap();
        let h1 = r.add(reg("io.example.reg.a", 1)).unwrap();
        let h2 = r.add(reg("io.example.reg.b", 1)).unwrap();
        let h3 = r.add(reg("io.example.reg.a", 2)).unwrap();
        assert!(h1 < h2 && h2 < h3, "handles are never reused");
        assert!(!r.remove(&a, h2), "another plugin's handle");
        assert!(r.remove(&a, h1) && !r.remove(&a, h1), "ended once");
        assert_eq!(r.end_run(&a, RunId(2)), vec![h3]);
        assert_eq!(r.all().iter().map(|(h, _)| *h).collect::<Vec<_>>(), vec![h2]);
        for _ in 0..STEAM_REGISTRATIONS_MAX {
            r.add(reg("io.example.reg.a", 3)).unwrap();
        }
        assert_eq!(r.add(reg("io.example.reg.a", 3)).unwrap_err().code, ErrorCode::Equota);
        r.add(reg("io.example.reg.b", 1)).unwrap();
    }

    /// (handle, first argument) of each delivery.
    fn got(out: Vec<Delivery>) -> Vec<(u64, i64)> {
        out.into_iter().map(|(h, _, a)| (h, a[0].as_i64().unwrap())).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn ten_callbacks_a_second_per_plugin_the_rest_wait_in_order() {
        let mut r = Registrations::default();
        let a1 = r.add(reg("io.example.reg.a", 1)).unwrap();
        let a2 = r.add(reg("io.example.reg.a", 1)).unwrap();
        let b = r.add(reg("io.example.reg.b", 1)).unwrap();
        let t0 = Instant::now();
        for i in 0..8 {
            r.push(&[a1, a2, b, 999], &[json!(i)]);
        }
        let (now, wake) = r.due(t0);
        let now = got(now);
        assert_eq!(now.iter().filter(|(h, _)| *h != b).count(), 10, "the plugin's two handles share its 10");
        assert_eq!(now.iter().filter(|(h, _)| *h == b).count(), 8, "another plugin has its own");
        assert_eq!(wake, Some(t0 + SECOND), "the other 6 of a's wait a second");
        assert_eq!(r.due(t0 + Duration::from_millis(999)), (vec![], None), "a wake-up is set already");
        let later = got(r.due(t0 + SECOND).0);
        assert_eq!(later, [(a1, 5), (a2, 5), (a1, 6), (a2, 6), (a1, 7), (a2, 7)], "in order");
        assert_eq!(r.due(t0 + SECOND * 3), (vec![], None), "none left");
    }

    #[tokio::test(start_paused = true)]
    async fn the_waiting_queue_is_capped_and_goes_with_its_handle_or_run() {
        let mut r = Registrations::default();
        let a = PluginId::new("io.example.reg.a").unwrap();
        let h1 = r.add(reg("io.example.reg.a", 1)).unwrap();
        let h2 = r.add(reg("io.example.reg.a", 1)).unwrap();
        for i in 0..STEAM_CALLBACKS_PER_SECOND + STEAM_CALLBACKS_QUEUED + 5 {
            r.push(&[h1], &[json!(i)]);
        }
        let t0 = Instant::now();
        let first = got(r.due(t0).0);
        assert_eq!(first[0], (h1, 15), "the 15 oldest were dropped for the newer");
        let mut rest = Vec::new();
        for s in 1..5 {
            rest.extend(got(r.due(t0 + SECOND * s).0));
        }
        assert_eq!(first.len() + rest.len(), STEAM_CALLBACKS_QUEUED);
        assert_eq!(rest.last(), Some(&(h1, (STEAM_CALLBACKS_PER_SECOND + STEAM_CALLBACKS_QUEUED + 4) as i64)));
        let t1 = t0 + SECOND * 10;
        for i in 0..20 {
            r.push(&[h1, h2], &[json!(i)]);
        }
        assert_eq!(r.due(t1).0.len(), 10);
        assert!(r.remove(&a, h1));
        assert!(got(r.due(t1 + SECOND).0).iter().all(|(h, _)| *h == h2), "an ended handle's callbacks go with it");
        r.push(&[h2], &[json!(0)]);
        r.end_run(&a, RunId(1));
        assert_eq!(r.due(t1 + SECOND * 2), (vec![], None), "and a run's with the run");
    }
}
