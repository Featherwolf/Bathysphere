// SPDX-License-Identifier: MIT
//! The native backend's lines (Phase D, §5.5): the §5.2 envelope on the bridge's private stdio,
//! with hostd's `init` for a backend, the `decky.call` invoke, and the bridge's `part` and `emit`.
//!
//! * [`HostToBackend`]: `init`, `result` (to the backend's broker calls), `invoke` (`decky.call`),
//!   `shutdown` (with `uninstall` when the plugin is uninstalled).
//! * [`BackendToHost`]: `ready`, `call`, `reply` (to `decky.call`; after `part` lines when the
//!   value is over the inline payload rule), `part`, `emit`.
//!
//! As on the runtime pipe, every decoding failure is a protocol violation.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use super::broker::{methods::BackendCall, parse_params, BackendCallParams};
use super::{json_nesting_depth, serialize_envelope, Env, Outcome, MAX_INLINE_PAYLOAD_BYTES, MAX_JSON_DEPTH};

/// The one invoke a backend answers: `backend.call` from the frontend, with the same params.
pub const DECKY_CALL: &str = "decky.call";
/// The keys of `init`'s `env`, exactly these (§5.5 Lifecycle): the stand-ins read every one at import.
pub const BACKEND_ENV: [&str; 13] = [
    "HOME",
    "USER",
    "DECKY_USER",
    "DECKY_USER_HOME",
    "DECKY_HOME",
    "DECKY_PLUGIN_DIR",
    "DECKY_PLUGIN_NAME",
    "DECKY_PLUGIN_VERSION",
    "DECKY_PLUGIN_AUTHOR",
    "DECKY_PLUGIN_SETTINGS_DIR",
    "DECKY_PLUGIN_RUNTIME_DIR",
    "DECKY_PLUGIN_LOG_DIR",
    "DECKY_PLUGIN_LOG",
];

/// hostd's first line to a backend (§5.5 Lifecycle).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendInit {
    /// The [`BACKEND_ENV`] values.
    pub env: BTreeMap<String, String>,
    /// `plugin.json`'s `api_version`, left out when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub api_version: Option<u32>,
    /// The manifest's `backend`.
    pub backend: String,
    /// The manifest's `programs`.
    pub programs: Vec<String>,
    /// Each declared action's id mapped to its command line (§12).
    pub actions: BTreeMap<String, Vec<String>>,
}

impl BackendInit {
    fn check(&self) -> Result<(), String> {
        if self.env.len() != BACKEND_ENV.len() || !BACKEND_ENV.iter().all(|k| self.env.contains_key(*k)) {
            return Err(format!("`init` message: `env` holds exactly {}", BACKEND_ENV.join(", ")));
        }
        if let Some(id) = self.actions.iter().find(|(id, argv)| !crate::rules::is_contribution_id(id) || argv.is_empty()).map(|(id, _)| id)
        {
            return Err(format!("`init` message: action `{id}` needs an action id and a command line"));
        }
        Ok(())
    }
}

/// hostd → backend.
#[derive(Debug, Clone, PartialEq)]
pub enum HostToBackend {
    /// `{"t":"init","env":{…},"api_version":1,"backend":"main.py","programs":[…],"actions":{…}}`
    Init(Box<BackendInit>),
    /// `{"t":"result","id":7,"ok":true,"v":…}`: the answer to a backend `call`.
    Result {
        /// The `call` id.
        id: u64,
        /// Value or error.
        outcome: Outcome,
    },
    /// `{"t":"invoke","id":3,"m":"decky.call","p":{"method":"…","args":[…]}}`.
    Invoke {
        /// Invoke id (echoed in `reply`).
        id: u64,
        /// The `backend.call` params it carries.
        p: BackendCallParams,
    },
    /// `{"t":"shutdown"}`, and `{"t":"shutdown","uninstall":true}` when the plugin is uninstalled.
    Shutdown {
        /// Run `_uninstall` after `_unload`.
        uninstall: bool,
    },
}

/// backend → hostd.
#[derive(Debug, Clone, PartialEq)]
pub enum BackendToHost {
    /// `{"t":"ready"}`, once the plugin is imported and `_migration` has run.
    Ready,
    /// `{"t":"call","id":7,"m":"net.fetch","p":{…}}`: a broker call, checked as the frontend's.
    Call {
        /// Call id (echoed in `result`).
        id: u64,
        /// Broker method.
        m: String,
        /// Params (`{}` when absent).
        p: Value,
    },
    /// `{"t":"reply","id":3,"ok":true,"v":…}`: the answer to `decky.call` (`"v":null` after `part`s).
    Reply {
        /// The invoke id.
        id: u64,
        /// Value or error.
        outcome: Outcome,
    },
    /// `{"t":"part","id":3,"data":"…"}`: a piece of a reply over the inline payload rule.
    Part {
        /// The invoke id.
        id: u64,
        /// At most 768 KiB of the reply's JSON text.
        data: String,
    },
    /// `{"t":"emit","event":"…","args":[…]}`: `decky.emit`, delivered to the frontend as
    /// `backend.event`. The args keep to the inline payload rule and nest at most 126 levels, and
    /// the event name is short, so the delivering invoke fits a line and nests at most 128.
    Emit {
        /// Event name, 1–256 characters without control characters.
        event: String,
        /// Arguments.
        args: Vec<Value>,
    },
}

fn t(m: &mut Map<String, Value>, kind: &str) {
    m.insert("t".into(), Value::String(kind.into()));
}

impl HostToBackend {
    fn to_map(&self) -> Map<String, Value> {
        let mut m = Map::new();
        match self {
            HostToBackend::Init(init) => {
                t(&mut m, "init");
                if let Ok(Value::Object(o)) = serde_json::to_value(init) {
                    m.extend(o);
                }
            }
            HostToBackend::Result { id, outcome } => {
                t(&mut m, "result");
                m.insert("id".into(), (*id).into());
                outcome.put(&mut m);
            }
            HostToBackend::Invoke { id, p } => {
                t(&mut m, "invoke");
                m.insert("id".into(), (*id).into());
                m.insert("m".into(), DECKY_CALL.into());
                m.insert("p".into(), serde_json::to_value(p).unwrap_or(Value::Null));
            }
            HostToBackend::Shutdown { uninstall } => {
                t(&mut m, "shutdown");
                if *uninstall {
                    m.insert("uninstall".into(), Value::Bool(true));
                }
            }
        }
        m
    }

    fn from_map(v: &Map<String, Value>) -> Result<Self, String> {
        let (e, kind) = Env::new(v, "t")?;
        Ok(match kind {
            "init" => {
                let mut fields = v.clone();
                fields.remove("t");
                let init: BackendInit = serde_json::from_value(Value::Object(fields)).map_err(|err| format!("`init` message: {err}"))?;
                init.check()?;
                HostToBackend::Init(Box::new(init))
            }
            "result" => {
                e.only(&["t", "id", "ok", "v", "e"])?;
                HostToBackend::Result { id: e.id("id")?, outcome: Outcome::take(v)? }
            }
            "invoke" => {
                e.only(&["t", "id", "m", "p"])?;
                if e.string("m")? != DECKY_CALL {
                    return Err(format!("`invoke` message: a backend answers only `{DECKY_CALL}`"));
                }
                let p = parse_params::<BackendCall>(&e.params()).map_err(|err| format!("`invoke` message: {}", err.message))?;
                HostToBackend::Invoke { id: e.id("id")?, p }
            }
            "shutdown" => {
                e.only(&["t", "uninstall"])?;
                let uninstall = match v.get("uninstall") {
                    None => false,
                    Some(Value::Bool(b)) => *b,
                    Some(_) => return Err("`shutdown` message: `uninstall` must be a boolean".into()),
                };
                HostToBackend::Shutdown { uninstall }
            }
            other => return Err(format!("unknown message type `{other}`")),
        })
    }
}

impl BackendToHost {
    fn to_map(&self) -> Map<String, Value> {
        let mut m = Map::new();
        match self {
            BackendToHost::Ready => t(&mut m, "ready"),
            BackendToHost::Call { id, m: method, p } => {
                t(&mut m, "call");
                m.insert("id".into(), (*id).into());
                m.insert("m".into(), Value::String(method.clone()));
                m.insert("p".into(), p.clone());
            }
            BackendToHost::Reply { id, outcome } => {
                t(&mut m, "reply");
                m.insert("id".into(), (*id).into());
                outcome.put(&mut m);
            }
            BackendToHost::Part { id, data } => {
                t(&mut m, "part");
                m.insert("id".into(), (*id).into());
                m.insert("data".into(), Value::String(data.clone()));
            }
            BackendToHost::Emit { event, args } => {
                t(&mut m, "emit");
                m.insert("event".into(), Value::String(event.clone()));
                m.insert("args".into(), Value::Array(args.clone()));
            }
        }
        m
    }

    fn from_map(v: &Map<String, Value>) -> Result<Self, String> {
        let (e, kind) = Env::new(v, "t")?;
        Ok(match kind {
            "ready" => {
                e.only(&["t"])?;
                BackendToHost::Ready
            }
            "call" => {
                e.only(&["t", "id", "m", "p"])?;
                BackendToHost::Call { id: e.id("id")?, m: e.string("m")?, p: e.params() }
            }
            "reply" => {
                e.only(&["t", "id", "ok", "v", "e"])?;
                BackendToHost::Reply { id: e.id("id")?, outcome: Outcome::take(v)? }
            }
            "part" => {
                let (id, data) = e.part()?;
                BackendToHost::Part { id, data }
            }
            "emit" => {
                e.only(&["t", "event", "args"])?;
                let args: Vec<Value> = e.typed("args")?;
                let text = serde_json::to_vec(&args).map_err(|err| err.to_string())?;
                if text.len() > MAX_INLINE_PAYLOAD_BYTES || json_nesting_depth(&text) > MAX_JSON_DEPTH - 2 {
                    return Err("`emit` message: `args` are over 768 KiB or nest more than 126 levels".into());
                }
                let event = e.string("event")?;
                if !(1..=256).contains(&event.chars().count()) || crate::rules::has_control(&event) {
                    return Err("`emit` message: `event` is 1–256 characters without control characters".into());
                }
                BackendToHost::Emit { event, args }
            }
            other => return Err(format!("unknown message type `{other}`")),
        })
    }
}

macro_rules! envelope_serde {
    ($($ty:ident),*) => {$(
        impl Serialize for $ty {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                serialize_envelope(self.to_map(), s)
            }
        }

        impl<'de> Deserialize<'de> for $ty {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let m = Map::<String, Value>::deserialize(d)?;
                $ty::from_map(&m).map_err(serde::de::Error::custom)
            }
        }
    )*};
}

envelope_serde!(HostToBackend, BackendToHost);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::codec::{decode_line, encode_line};
    use serde_json::json;

    fn host(v: Value) -> Result<HostToBackend, String> {
        decode_line(v.to_string().as_bytes()).map_err(|e| e.to_string())
    }

    fn backend(v: Value) -> Result<BackendToHost, String> {
        decode_line(v.to_string().as_bytes()).map_err(|e| e.to_string())
    }

    /// Every `env` value the stand-ins read.
    fn env() -> Map<String, Value> {
        BACKEND_ENV.iter().map(|k| (k.to_string(), json!(format!("value of {k}")))).collect()
    }

    #[test]
    fn every_line_decodes_and_round_trips() {
        let init = json!({"t": "init", "env": env(), "api_version": 1, "backend": "main.py", "programs": ["/usr/bin/ffprobe"],
                          "actions": {"ntp-on": ["/usr/bin/timedatectl", "set-ntp", "true"]}});
        for v in [
            init.clone(),
            json!({"t": "result", "id": 7, "ok": true, "v": {"status": 200}}),
            json!({"t": "invoke", "id": 3, "m": "decky.call", "p": {"method": "get", "args": [1, null]}}),
            json!({"t": "invoke", "id": 4, "m": "decky.call", "p": {"method": "set", "kwargs": {"key": null}}}),
            json!({"t": "shutdown"}),
            json!({"t": "shutdown", "uninstall": true}),
        ] {
            let m = host(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"));
            assert_eq!(host(serde_json::from_slice(&encode_line(&m).unwrap()).unwrap()).unwrap(), m, "{v}");
        }
        let HostToBackend::Init(i) = host(init).unwrap() else { panic!() };
        assert_eq!((i.api_version, &i.actions["ntp-on"][0][..]), (Some(1), "/usr/bin/timedatectl"));
        assert_eq!(host(json!({"t": "shutdown", "uninstall": false})).unwrap(), HostToBackend::Shutdown { uninstall: false });
        for v in [
            json!({"t": "ready"}),
            json!({"t": "call", "id": 7, "m": "actions.run", "p": {"id": "ntp-on"}}),
            json!({"t": "reply", "id": 3, "ok": true, "v": null}),
            json!({"t": "reply", "id": 3, "ok": false, "e": {"code": "EPLUGIN", "message": "KeyError: 'x'"}}),
            json!({"t": "part", "id": 3, "data": "{\"a\":"}),
            json!({"t": "emit", "event": "progress", "args": [50, null, {"done": false}]}),
        ] {
            let m = backend(v.clone()).unwrap_or_else(|e| panic!("{v}: {e}"));
            assert_eq!(backend(serde_json::from_slice(&encode_line(&m).unwrap()).unwrap()).unwrap(), m, "{v}");
        }
    }

    #[test]
    fn lines_outside_the_rules_are_protocol_violations() {
        let init = |patch: Value| {
            let mut v = json!({"t": "init", "env": env(), "backend": "main.py", "programs": [], "actions": {}});
            v.as_object_mut().unwrap().extend(patch.as_object().unwrap().clone());
            v
        };
        let env_with = |k: &str, v: Option<&str>| {
            let mut e = env();
            match v {
                Some(v) => e.insert(k.into(), json!(v)),
                None => e.remove(k),
            };
            json!({"env": e})
        };
        assert!(host(init(json!({}))).is_ok());
        for bad in [
            // `env` holds exactly the values the stand-ins read: one missing would crash the bridge at import.
            init(json!({"env": {}})),
            init(env_with("DECKY_PLUGIN_NAME", None)),
            init(env_with("DECKY_PLUGIN_LOG", None)),
            init(env_with("DECKY_VERSION", Some("v3.3.1"))),
            init(env_with("LD_PRELOAD", Some("/tmp/x.so"))),
            init(json!({"api_version": null})),
            init(json!({"api_version": -1})),
            init(json!({"actions": {"ntp-on": []}})),
            init(json!({"actions": {"Ntp": ["/usr/bin/timedatectl"]}})),
            init(json!({"locale": "en"})),
            json!({"t": "invoke", "id": 3, "m": "render", "p": {}}),
            json!({"t": "invoke", "id": 3, "m": "decky.call", "p": {"method": "x", "args": [], "kwargs": {}}}),
            json!({"t": "invoke", "id": 3, "m": "decky.call", "p": {"method": "x", "args": ["a".repeat(MAX_INLINE_PAYLOAD_BYTES)]}}),
            json!({"t": "shutdown", "uninstall": 1}),
            json!({"t": "timer", "id": 1}),
        ] {
            assert!(host(bad.clone()).is_err(), "{bad}");
        }
        let deep = |n: usize| (0..n).fold(json!(1), |v, _| json!([v]));
        assert!(backend(json!({"t": "emit", "event": "e", "args": [deep(125)]})).is_ok(), "args nest 126 levels");
        assert!(backend(json!({"t": "emit", "event": "é".repeat(256), "args": []})).is_ok(), "an event name of 256 characters");
        for bad in [
            json!({"t": "emit", "event": "e", "args": [deep(126)]}),
            json!({"t": "emit", "event": "e", "args": ["a".repeat(MAX_INLINE_PAYLOAD_BYTES)]}),
            json!({"t": "emit", "event": "e"}),
            // The event name keeps the delivering invoke within a line.
            json!({"t": "emit", "event": "", "args": []}),
            json!({"t": "emit", "event": "e".repeat(257), "args": []}),
            json!({"t": "emit", "event": "e\n", "args": []}),
            json!({"t": "part", "id": 3, "data": "a".repeat(MAX_INLINE_PAYLOAD_BYTES + 1)}),
            json!({"t": "part", "id": 3, "data": "a", "v": 1}),
            json!({"t": "log", "level": "info", "msg": "x"}),
        ] {
            assert!(backend(bad.clone()).is_err(), "{bad}");
        }
    }
}
