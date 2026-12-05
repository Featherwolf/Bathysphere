// SPDX-License-Identifier: GPL-2.0-or-later
//! Plugin registrations of reviewed `Register*` methods (§7.2). `steam.call` of a `register` entry gives the plugin
//! a new handle and asks the shim to register for it (`shim.register`); the shim keeps one Steam registration per
//! method and arguments, shared with its own, and sends each callback once for every handle that shares it
//! (`shim.callback`). hostd hands it to the run that registered as the invoke `steam.callback`, at most
//! [`STEAM_CALLBACKS_PER_SECOND`] a second per plugin (the rest are dropped). `steam.unregister` ends one handle,
//! the end of a run ends all of its own, and a new injection gets every live handle again.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::time::Duration;

use serde_json::Value;
use tokio::time::Instant;

use bathys_proto::rpc::broker::limits::{STEAM_CALLBACKS_PER_SECOND, STEAM_REGISTRATIONS_MAX};

use crate::types::{rpc_err, ErrorCode, PluginId, RpcResult, RunId};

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

/// The live registrations, by handle.
#[derive(Debug, Default)]
pub struct Registrations {
    last: u64,
    regs: BTreeMap<u64, Reg>,
    sent: HashMap<PluginId, VecDeque<Instant>>,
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

    /// End `handle` when `plugin` holds it; `true` when it did.
    pub fn remove(&mut self, plugin: &PluginId, handle: u64) -> bool {
        self.regs.get(&handle).is_some_and(|r| &r.plugin == plugin) && self.regs.remove(&handle).is_some()
    }

    /// End every handle of `plugin`'s run `run`; returns them.
    pub fn end_run(&mut self, plugin: &PluginId, run: RunId) -> Vec<u64> {
        let gone: Vec<u64> =
            self.regs.iter().filter(|(_, r)| &r.plugin == plugin && r.run == run).map(|(h, _)| *h).collect();
        self.sent.remove(plugin);
        gone.into_iter().filter(|h| self.regs.remove(h).is_some()).collect()
    }

    /// Every live registration (a new injection registers them again).
    pub fn all(&self) -> Vec<(u64, Reg)> {
        self.regs.iter().map(|(h, r)| (*h, r.clone())).collect()
    }

    /// The registrations a callback of `handles` goes to at `now`, each plugin's within its rate (the others are
    /// dropped); a handle that is not live is ignored.
    pub fn deliveries(&mut self, handles: &[u64], now: Instant) -> Vec<(u64, Reg)> {
        let mut out = Vec::new();
        for h in handles {
            let Some(r) = self.regs.get(h) else { continue };
            let sent = self.sent.entry(r.plugin.clone()).or_default();
            while sent.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1)) {
                sent.pop_front();
            }
            if sent.len() < STEAM_CALLBACKS_PER_SECOND {
                sent.push_back(now);
                out.push((*h, r.clone()));
            }
        }
        out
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

    #[tokio::test(start_paused = true)]
    async fn at_most_ten_callbacks_a_second_per_plugin() {
        let mut r = Registrations::default();
        let a1 = r.add(reg("io.example.reg.a", 1)).unwrap();
        let a2 = r.add(reg("io.example.reg.a", 1)).unwrap();
        let b = r.add(reg("io.example.reg.b", 1)).unwrap();
        let t0 = Instant::now();
        let mut got = Vec::new();
        for i in 0..8 {
            got.extend(r.deliveries(&[a1, a2, b, 999], t0 + Duration::from_millis(i)).into_iter().map(|(h, _)| h));
        }
        assert_eq!(got.iter().filter(|h| **h != b).count(), 10, "the plugin's two handles share its 10");
        assert_eq!(got.iter().filter(|h| **h == b).count(), 8, "another plugin has its own");
        assert!(r.deliveries(&[a1], t0 + Duration::from_millis(999)).is_empty());
        assert_eq!(r.deliveries(&[a1], t0 + Duration::from_millis(1000)).len(), 1, "a second later");
    }
}
