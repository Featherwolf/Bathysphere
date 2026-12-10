// SPDX-License-Identifier: MIT
//! Runtime protocol (§5.2): newline-delimited JSON over the sandbox's stdio.
//!
//! * [`HostToRuntime`] / [`RuntimeToHost`]: the two message enums, tagged by `"t"`. Decoding is
//!   strict: an unknown `t`, a missing, mistyped or unknown envelope field, an id outside
//!   `0..=2^53−1` or a `result`/`reply` with both or neither of `v` and `e` fails, and hostd
//!   treats every such failure as a protocol violation ([`ProtocolViolation`]). `p` (any value)
//!   and `tree` (any value) are decoded later: a `p` that is not an object gets `EINVAL`, a
//!   tree that breaks §6 draws the error card.
//! * [`Outcome`]: the `{"ok":true,"v":…}` / `{"ok":false,"e":{code,message}}` part of `result` and
//!   `reply` (also used by the hostd API, §8.2, and the shim, §7.1).
//! * [`ErrorCode`]: the §5.2 error codes, serialized as the exact strings (`"EPERM"` …).
//! * [`Invoke`] / [`HostEvent`]: typed views of `invoke` methods and `event` payloads.
//! * [`codec`]: line framing with the 1 MiB limit. [`broker`]: typed params/results of every
//!   broker method of §5.3. [`backend`]: the native backend's lines (Phase D, §5.5).

pub mod backend;
pub mod broker;
pub mod codec;

use std::collections::BTreeMap;
use std::fmt;
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::layers::LayerFlags;
use crate::manifest::{Manifest, Surface, SurfaceKind};
use crate::strict::{NullRule, MAX_SAFE_INTEGER};
use crate::ui::HandlerId;

pub use codec::{decode_line, encode_line, json_nesting_depth, CodecError, LineReader, LineSplitter, MAX_JSON_DEPTH, MAX_LINE_BYTES};

crate::strict::object_only!(RpcError, FocusCtx, AppCtx, RouteCtx);

/// Largest message id (and `inst`): 2^53 − 1.
pub const MAX_MESSAGE_ID: u64 = MAX_SAFE_INTEGER;
/// Largest `timer.set` `ms`: 2^31 − 1.
pub const MAX_TIMER_MS: u64 = (1 << 31) - 1;
/// At most this many active timers per plugin; more is a protocol violation.
pub const MAX_ACTIVE_TIMERS: usize = 1000;
/// hostd keeps at most this many `log` lines per second per plugin (`console.*` included).
pub const LOG_LINES_PER_SECOND: u32 = 50;
/// A `log` `msg` is cut to this many bytes.
pub const MAX_LOG_MSG_BYTES: usize = 4096;
/// Each plugin's log file is capped at this size, with one rotation.
pub const MAX_LOG_FILE_BYTES: u64 = 1024 * 1024;
/// hostd forwards at most this many trees per second per surface instance to Home, the overlay
/// and web clients …
pub const TREES_PER_SECOND: u32 = 10;
/// … and at most this many to shim-l3.
pub const SHIM_TREES_PER_SECOND: u32 = 4;
/// Inline payload rule: bytes carried inline in a param or result are at most 768 KiB encoded.
pub const MAX_INLINE_PAYLOAD_BYTES: usize = 768 * 1024;
/// (Phase D, §5.5) A `decky.call` reply, and the `backend.call` result that carries it, sent in `part` lines: at
/// most this many bytes of JSON text.
pub const MAX_PARTS_BYTES: usize = 16 * 1024 * 1024;
/// A changed `{appid?}` ctx re-renders open panel and Quick Access tab instances after this
/// debounce.
pub const CTX_RERENDER_DEBOUNCE: Duration = Duration::from_millis(250);

// ---------------------------------------------------------------------------------------------
// Errors and outcomes
// ---------------------------------------------------------------------------------------------

/// Error codes (§5.2), serialized as the exact strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ErrorCode {
    /// Permission not granted, or layer not declared.
    #[serde(rename = "EPERM")]
    Eperm,
    /// Invalid arguments or unknown method.
    #[serde(rename = "EINVAL")]
    Einval,
    /// Not available on this device.
    #[serde(rename = "ENOTSUP")]
    Enotsup,
    /// Rate limit hit.
    #[serde(rename = "ERATE")]
    Erate,
    /// Quota exceeded (or an inline payload too large).
    #[serde(rename = "EQUOTA")]
    Equota,
    /// Network error.
    #[serde(rename = "ENET")]
    Enet,
    /// Timed out.
    #[serde(rename = "ETIMEDOUT")]
    Etimedout,
    /// Host-side failure.
    #[serde(rename = "EINTERNAL")]
    Einternal,
    /// The plugin threw.
    #[serde(rename = "EPLUGIN")]
    Eplugin,
    /// Not found.
    #[serde(rename = "ENOENT")]
    Enoent,
    /// Busy or refused for now.
    #[serde(rename = "EBUSY")]
    Ebusy,
}

impl ErrorCode {
    /// Every code, in §5.2 order.
    pub const ALL: [ErrorCode; 11] = [
        ErrorCode::Eperm,
        ErrorCode::Einval,
        ErrorCode::Enotsup,
        ErrorCode::Erate,
        ErrorCode::Equota,
        ErrorCode::Enet,
        ErrorCode::Etimedout,
        ErrorCode::Einternal,
        ErrorCode::Eplugin,
        ErrorCode::Enoent,
        ErrorCode::Ebusy,
    ];

    /// The wire string.
    pub const fn as_str(self) -> &'static str {
        match self {
            ErrorCode::Eperm => "EPERM",
            ErrorCode::Einval => "EINVAL",
            ErrorCode::Enotsup => "ENOTSUP",
            ErrorCode::Erate => "ERATE",
            ErrorCode::Equota => "EQUOTA",
            ErrorCode::Enet => "ENET",
            ErrorCode::Etimedout => "ETIMEDOUT",
            ErrorCode::Einternal => "EINTERNAL",
            ErrorCode::Eplugin => "EPLUGIN",
            ErrorCode::Enoent => "ENOENT",
            ErrorCode::Ebusy => "EBUSY",
        }
    }

    /// Parse a wire string.
    pub fn from_name(s: &str) -> Option<ErrorCode> {
        ErrorCode::ALL.into_iter().find(|c| c.as_str() == s)
    }

    /// The code a rejected invoke handler is answered with (§5.2): the error's own `code` when it
    /// is one of the codes, else `EPLUGIN`.
    pub fn for_plugin_error(code: Option<&str>) -> ErrorCode {
        code.and_then(ErrorCode::from_name).unwrap_or(ErrorCode::Eplugin)
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `{"code":"EPERM","message":"..."}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(remote = "Self", deny_unknown_fields)]
#[error("{code}: {message}")]
pub struct RpcError {
    /// Error code.
    pub code: ErrorCode,
    /// Human-readable message.
    pub message: String,
}

impl RpcError {
    /// Build an error.
    pub fn new(code: ErrorCode, message: impl Into<String>) -> RpcError {
        RpcError { code, message: message.into() }
    }

    /// `EINVAL` with a message.
    pub fn invalid(message: impl Into<String>) -> RpcError {
        RpcError::new(ErrorCode::Einval, message)
    }
}

/// The outcome part of `result`/`reply` (and hostd API responses): `{"ok":true,"v":<any>}` or
/// `{"ok":false,"e":{code,message}}`. Exactly one of `v` and `e` is present, matching `ok`.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// `ok: true` with value `v`.
    Ok(Value),
    /// `ok: false` with error `e`.
    Err(RpcError),
}

impl Outcome {
    /// Convert into a `Result`.
    pub fn into_result(self) -> Result<Value, RpcError> {
        match self {
            Outcome::Ok(v) => Ok(v),
            Outcome::Err(e) => Err(e),
        }
    }

    /// Serialize `v` into a success outcome (failure to serialize becomes `EINTERNAL`).
    pub fn from_serialize<T: Serialize>(v: &T) -> Outcome {
        match serde_json::to_value(v) {
            Ok(v) => Outcome::Ok(v),
            Err(e) => Outcome::Err(RpcError::new(ErrorCode::Einternal, e.to_string())),
        }
    }

    /// Decode a success value into `T`; an error outcome is returned as is, a value that does
    /// not decode becomes `EINVAL`.
    pub fn decode<T: DeserializeOwned>(self) -> Result<T, RpcError> {
        let v = self.into_result()?;
        serde_json::from_value(v).map_err(|e| RpcError::new(ErrorCode::Einval, e.to_string()))
    }

    /// Read `ok`/`v`/`e` from an envelope object (strict: see the type docs).
    pub(crate) fn take(m: &Map<String, Value>) -> Result<Outcome, String> {
        let ok = match m.get("ok") {
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("`ok` must be a boolean".into()),
            None => return Err("missing `ok`".into()),
        };
        match (ok, m.get("v"), m.get("e")) {
            (true, Some(v), None) => Ok(Outcome::Ok(v.clone())),
            (false, None, Some(e)) => {
                let e: RpcError = serde_json::from_value(e.clone()).map_err(|err| format!("invalid `e`: {err}"))?;
                Ok(Outcome::Err(e))
            }
            (_, Some(_), Some(_)) => Err("an outcome carries both `v` and `e`".into()),
            (_, None, None) => Err("an outcome carries neither `v` nor `e`".into()),
            (true, None, Some(_)) => Err("`ok: true` must carry `v`, not `e`".into()),
            (false, Some(_), None) => Err("`ok: false` must carry `e`, not `v`".into()),
        }
    }

    /// Write `ok`/`v`/`e` into an envelope object.
    pub(crate) fn put(&self, m: &mut Map<String, Value>) {
        match self {
            Outcome::Ok(v) => {
                m.insert("ok".into(), Value::Bool(true));
                m.insert("v".into(), v.clone());
            }
            Outcome::Err(e) => {
                m.insert("ok".into(), Value::Bool(false));
                m.insert("e".into(), serde_json::to_value(e).unwrap_or(Value::Null));
            }
        }
    }
}

impl From<Result<Value, RpcError>> for Outcome {
    fn from(r: Result<Value, RpcError>) -> Self {
        match r {
            Ok(v) => Outcome::Ok(v),
            Err(e) => Outcome::Err(e),
        }
    }
}

impl Serialize for Outcome {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut m = Map::new();
        self.put(&mut m);
        m.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Outcome {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = Map::<String, Value>::deserialize(d)?;
        for k in m.keys() {
            if !matches!(k.as_str(), "ok" | "v" | "e") {
                return Err(serde::de::Error::custom(format!("unknown field `{k}`")));
            }
        }
        Outcome::take(&m).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------------------------
// Envelope decoding helpers
// ---------------------------------------------------------------------------------------------

/// Envelope reader over one message object.
pub(crate) struct Env<'a> {
    pub(crate) m: &'a Map<String, Value>,
    pub(crate) kind: &'a str,
}

impl<'a> Env<'a> {
    pub(crate) fn new(v: &'a Map<String, Value>, tag: &str) -> Result<(Env<'a>, &'a str), String> {
        let kind = match v.get(tag) {
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err(format!("`{tag}` must be a string")),
            None => return Err(format!("missing `{tag}`")),
        };
        Ok((Env { m: v, kind }, kind))
    }

    pub(crate) fn only(&self, allowed: &[&str]) -> Result<(), String> {
        for k in self.m.keys() {
            if !allowed.contains(&k.as_str()) {
                return Err(format!("`{}` message: unknown field `{k}`", self.kind));
            }
        }
        Ok(())
    }

    pub(crate) fn get(&self, k: &str) -> Result<&'a Value, String> {
        self.m.get(k).ok_or_else(|| format!("`{}` message: missing `{k}`", self.kind))
    }

    pub(crate) fn id(&self, k: &str) -> Result<u64, String> {
        match self.get(k)?.as_u64() {
            Some(n) if n <= MAX_MESSAGE_ID && self.get(k)?.is_u64() => Ok(n),
            _ => Err(format!("`{}` message: `{k}` must be an integer from 0 to 2^53 - 1", self.kind)),
        }
    }

    pub(crate) fn opt_id(&self, k: &str) -> Result<Option<u64>, String> {
        if self.m.contains_key(k) {
            self.id(k).map(Some)
        } else {
            Ok(None)
        }
    }

    pub(crate) fn string(&self, k: &str) -> Result<String, String> {
        match self.get(k)? {
            Value::String(s) => Ok(s.clone()),
            _ => Err(format!("`{}` message: `{k}` must be a string", self.kind)),
        }
    }

    pub(crate) fn typed<T: DeserializeOwned>(&self, k: &str) -> Result<T, String> {
        serde_json::from_value(self.get(k)?.clone()).map_err(|e| format!("`{}` message: invalid `{k}`: {e}", self.kind))
    }

    /// `p`: absent → `{}`; anything else kept as is (decoded later per method).
    pub(crate) fn params(&self) -> Value {
        self.m.get("p").cloned().unwrap_or_else(empty_object)
    }

    /// A `part` line's `{id, data}` (Phase D, §5.5): `data` at most 768 KiB.
    pub(crate) fn part(&self) -> Result<(u64, String), String> {
        self.only(&["t", "id", "data"])?;
        let data = self.string("data")?;
        if data.len() > MAX_INLINE_PAYLOAD_BYTES {
            return Err("`part` message: `data` is over 768 KiB".into());
        }
        Ok((self.id("id")?, data))
    }
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

/// A runtime line that breaks the protocol (§5.2): hostd kills the sandbox, logs
/// `protocol error`, and counts it as a crash (§4).
#[derive(Debug, thiserror::Error)]
#[error("protocol error: {0}")]
pub struct ProtocolViolation(pub CodecError);

/// Decode one line the runtime wrote. Every failure is a protocol violation.
pub fn decode_runtime_line(line: &[u8]) -> Result<RuntimeToHost, ProtocolViolation> {
    codec::decode_line(line).map_err(ProtocolViolation)
}

// ---------------------------------------------------------------------------------------------
// Messages
// ---------------------------------------------------------------------------------------------

/// Log level of a `log` message and of `__bathys.log`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    /// `debug`
    Debug,
    /// `info`
    Info,
    /// `warn`
    Warn,
    /// `error`
    Error,
}

/// Is `s` a BCP 47 language tag in the simple form hostd sends (`en`, `pt-BR`, `zh-Hant-TW`):
/// subtags of 1–8 ASCII letters or digits joined by `-`, the first 2–8 letters?
pub fn is_bcp47(s: &str) -> bool {
    let mut parts = s.split('-');
    let first = parts.next().unwrap_or_default();
    (2..=8).contains(&first.len())
        && first.bytes().all(|b| b.is_ascii_alphabetic())
        && parts.all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()))
        && s.len() <= 64
}

/// Steam's own language name (`english`, `brazilian`, `schinese`): 1–32 ASCII lowercase letters.
pub fn is_steam_language(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase())
}

/// `init.memoryLimitMb` when absent: the default sandbox linear-memory cap (§5.1).
pub const DEFAULT_MEMORY_LIMIT_MB: u32 = 64;
/// The accepted `init.memoryLimitMb` range.
pub const MEMORY_LIMIT_MB_RANGE: std::ops::RangeInclusive<u32> = 16..=4096;
/// The part of the sandbox memory the runtime keeps outside the QuickJS heap: the heap is capped
/// at `memoryLimitMb` minus this (§5.2).
pub const RUNTIME_RESERVED_MB: u32 = 8;
/// The accepted `init.utcOffsetMin` range (Phase D, §5.6): UTC−12:00 to UTC+14:00.
pub const UTC_OFFSET_MIN_RANGE: std::ops::RangeInclusive<i32> = -720..=840;
/// `init.utcOffsets` has at most this many entries.
pub const MAX_UTC_OFFSETS: usize = 32;

/// The `init` message: first line the host writes (§5.2).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitMsg {
    /// The plugin's validated manifest.
    pub manifest: Manifest,
    /// Host API version ([`crate::HOST_API_VERSION_STR`]).
    pub api: String,
    /// UI locale, a BCP 47 tag ([`is_bcp47`]), e.g. `pt-BR`.
    pub locale: String,
    /// Steam's own language name from `registry.vdf` (left out when unknown).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub steam_language: Option<String>,
    /// Which layers are on for this plugin on this device.
    pub layers: LayerFlags,
    /// Current settings values.
    pub settings: Map<String, Value>,
    /// The sandbox's linear-memory cap in MiB (§5.1), in [`MEMORY_LIMIT_MB_RANGE`]; the runtime
    /// caps the QuickJS heap at it minus [`RUNTIME_RESERVED_MB`]. hostd always sends it; absent
    /// means [`DEFAULT_MEMORY_LIMIT_MB`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub memory_limit_mb: Option<u32>,
    /// The device's current UTC offset in minutes, in [`UTC_OFFSET_MIN_RANGE`] (Phase D), for the
    /// runtime's local `Date` methods (the sandbox has no time zone); absent means UTC.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utc_offset_min: Option<i32>,
    /// The device's UTC offsets around `init` (Phase D), so local times stay right across a change of the offset
    /// (daylight saving time): `[from, min]`, the offset in minutes from Unix ms `from` until the next entry's, oldest
    /// first, at most [`MAX_UTC_OFFSETS`]; the first also covers earlier times. hostd lists a year before `init` and
    /// every change up to a year after it, and leaves it out when the offset does not change in that time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub utc_offsets: Option<Vec<(i64, i32)>>,
}

impl InitMsg {
    /// `memoryLimitMb`, or [`DEFAULT_MEMORY_LIMIT_MB`] when absent.
    pub fn memory_limit_mb(&self) -> u32 {
        self.memory_limit_mb.unwrap_or(DEFAULT_MEMORY_LIMIT_MB)
    }
}

/// Host → runtime messages (§5.2), tagged by `"t"`.
#[derive(Debug, Clone, PartialEq)]
pub enum HostToRuntime {
    /// `{"t":"init","manifest":{…},"api":"1.2.0","locale":"pt-BR","steamLanguage":"brazilian","layers":{…},"settings":{…},"memoryLimitMb":64,"utcOffsetMin":-180}`
    Init(Box<InitMsg>),
    /// `{"t":"result","id":7,"ok":true,"v":…}`: reply to a runtime `call`.
    Result {
        /// The `call` id.
        id: u64,
        /// Value or error.
        outcome: Outcome,
    },
    /// `{"t":"invoke","id":3,"m":"render","p":{…}}`: the host asks the plugin; it answers `reply`.
    Invoke {
        /// Invoke id (echoed in `reply`).
        id: u64,
        /// Method ([`invoke_methods`]).
        m: String,
        /// Params (`{}` when absent).
        p: Value,
    },
    /// `{"t":"timer","id":12}`: a runtime timer fired.
    Timer {
        /// Timer id from `timer.set`.
        id: u64,
    },
    /// `{"t":"shutdown"}`.
    Shutdown,
    /// `{"t":"part","id":7,"data":"…"}` (Phase D, §5.5): a piece of a `backend.call` result over
    /// the inline payload rule. The pieces of one id, joined, are the result's compact JSON; the
    /// `result` with `"v":null` that follows completes it.
    Part {
        /// The `call` id.
        id: u64,
        /// At most 768 KiB of the JSON text.
        data: String,
    },
    /// `{"t":"zone","utcOffsetMin":-300,"utcOffsets":[…]}` (Phase D): the device's time zone or its offsets changed
    /// while the run goes on; `init`'s two fields from now on.
    Zone {
        /// As `init.utcOffsetMin`.
        utc_offset_min: i32,
        /// As `init.utcOffsets` (left out when the offset does not change around now).
        utc_offsets: Option<Vec<(i64, i32)>>,
    },
}

impl HostToRuntime {
    /// Build `init` for the current host API.
    pub fn init(manifest: Manifest, locale: impl Into<String>, layers: LayerFlags, settings: Map<String, Value>) -> Self {
        HostToRuntime::Init(Box::new(InitMsg {
            manifest,
            api: crate::HOST_API_VERSION_STR.to_owned(),
            locale: locale.into(),
            steam_language: None,
            layers,
            settings,
            memory_limit_mb: None,
            utc_offset_min: None,
            utc_offsets: None,
        }))
    }

    /// Successful `result`.
    pub fn result_ok(id: u64, v: Value) -> Self {
        HostToRuntime::Result { id, outcome: Outcome::Ok(v) }
    }

    /// Failed `result`.
    pub fn result_err(id: u64, code: ErrorCode, message: impl Into<String>) -> Self {
        HostToRuntime::Result { id, outcome: Outcome::Err(RpcError::new(code, message)) }
    }

    /// `invoke` from a typed [`Invoke`].
    pub fn invoke(id: u64, inv: &Invoke) -> Self {
        HostToRuntime::Invoke { id, m: inv.method().to_owned(), p: inv.params() }
    }

    fn to_map(&self) -> Map<String, Value> {
        let mut m = Map::new();
        let t = |m: &mut Map<String, Value>, t: &str| {
            m.insert("t".into(), Value::String(t.into()));
        };
        match self {
            HostToRuntime::Init(init) => {
                t(&mut m, "init");
                if let Ok(Value::Object(o)) = serde_json::to_value(init) {
                    m.extend(o);
                }
            }
            HostToRuntime::Result { id, outcome } => {
                t(&mut m, "result");
                m.insert("id".into(), (*id).into());
                outcome.put(&mut m);
            }
            HostToRuntime::Invoke { id, m: method, p } => {
                t(&mut m, "invoke");
                m.insert("id".into(), (*id).into());
                m.insert("m".into(), Value::String(method.clone()));
                m.insert("p".into(), p.clone());
            }
            HostToRuntime::Timer { id } => {
                t(&mut m, "timer");
                m.insert("id".into(), (*id).into());
            }
            HostToRuntime::Shutdown => t(&mut m, "shutdown"),
            HostToRuntime::Part { id, data } => {
                t(&mut m, "part");
                m.insert("id".into(), (*id).into());
                m.insert("data".into(), Value::String(data.clone()));
            }
            HostToRuntime::Zone { utc_offset_min, utc_offsets } => {
                t(&mut m, "zone");
                m.insert("utcOffsetMin".into(), (*utc_offset_min).into());
                if let Some(o) = utc_offsets {
                    m.insert("utcOffsets".into(), serde_json::json!(o));
                }
            }
        }
        m
    }

    fn from_map(v: &Map<String, Value>) -> Result<Self, String> {
        let (e, kind) = Env::new(v, "t")?;
        Ok(match kind {
            "init" => {
                e.only(&[
                    "t",
                    "manifest",
                    "api",
                    "locale",
                    "steamLanguage",
                    "layers",
                    "settings",
                    "memoryLimitMb",
                    "utcOffsetMin",
                    "utcOffsets",
                ])?;
                let manifest: Manifest = e.typed("manifest")?;
                let locale = e.string("locale")?;
                if !is_bcp47(&locale) {
                    return Err("`init` message: `locale` must be a BCP 47 tag".into());
                }
                let steam_language = match v.get("steamLanguage") {
                    None => None,
                    Some(Value::String(s)) if is_steam_language(s) => Some(s.clone()),
                    Some(_) => return Err("`init` message: `steamLanguage` must be Steam's language name".into()),
                };
                let settings = match e.get("settings")? {
                    Value::Object(o) => o.clone(),
                    _ => return Err("`init` message: `settings` must be an object".into()),
                };
                let memory_limit_mb = match v.get("memoryLimitMb") {
                    None => None,
                    Some(n) => match n.as_u64().and_then(|n| u32::try_from(n).ok()) {
                        Some(mb) if MEMORY_LIMIT_MB_RANGE.contains(&mb) => Some(mb),
                        _ => {
                            return Err(format!(
                                "`init` message: `memoryLimitMb` must be an integer in {}..={}",
                                MEMORY_LIMIT_MB_RANGE.start(),
                                MEMORY_LIMIT_MB_RANGE.end()
                            ))
                        }
                    },
                };
                let (utc_offset_min, utc_offsets) = utc_offsets(v, "init")?;
                HostToRuntime::Init(Box::new(InitMsg {
                    manifest,
                    api: e.string("api")?,
                    locale,
                    steam_language,
                    layers: e.typed("layers")?,
                    settings,
                    memory_limit_mb,
                    utc_offset_min,
                    utc_offsets,
                }))
            }
            "result" => {
                e.only(&["t", "id", "ok", "v", "e"])?;
                HostToRuntime::Result { id: e.id("id")?, outcome: Outcome::take(v)? }
            }
            "invoke" => {
                e.only(&["t", "id", "m", "p"])?;
                HostToRuntime::Invoke { id: e.id("id")?, m: e.string("m")?, p: e.params() }
            }
            "timer" => {
                e.only(&["t", "id"])?;
                HostToRuntime::Timer { id: e.id("id")? }
            }
            "shutdown" => {
                e.only(&["t"])?;
                HostToRuntime::Shutdown
            }
            "part" => {
                let (id, data) = e.part()?;
                HostToRuntime::Part { id, data }
            }
            "zone" => {
                e.only(&["t", "utcOffsetMin", "utcOffsets"])?;
                let (Some(utc_offset_min), utc_offsets) = utc_offsets(v, "zone")? else {
                    return Err("`zone` message: `utcOffsetMin` is required".into());
                };
                HostToRuntime::Zone { utc_offset_min, utc_offsets }
            }
            other => return Err(format!("unknown message type `{other}`")),
        })
    }
}

type UtcOffsets = (Option<i32>, Option<Vec<(i64, i32)>>);

/// `utcOffsetMin` and `utcOffsets` of an `init` or `zone` message (§5.2), each left out or in its range.
fn utc_offsets(v: &Map<String, Value>, msg: &str) -> Result<UtcOffsets, String> {
    let min = match v.get("utcOffsetMin") {
        None => None,
        Some(n) => match n.as_i64().and_then(|n| i32::try_from(n).ok()) {
            Some(m) if UTC_OFFSET_MIN_RANGE.contains(&m) => Some(m),
            _ => return Err(format!("`{msg}` message: `utcOffsetMin` must be an integer from -720 to 840")),
        },
    };
    let offsets = match v.get("utcOffsets").map(|o| serde_json::from_value::<Vec<(i64, i32)>>(o.clone())) {
        None => None,
        Some(Ok(o))
            if (1..=MAX_UTC_OFFSETS).contains(&o.len())
                && o.iter().all(|(_, m)| UTC_OFFSET_MIN_RANGE.contains(m))
                && o.windows(2).all(|w| w[0].0 < w[1].0) =>
        {
            Some(o)
        }
        Some(_) => {
            return Err(format!("`{msg}` message: `utcOffsets` must be 1 to 32 `[from, min]` pairs, `from` rising, `min` from -720 to 840"))
        }
    };
    Ok((min, offsets))
}

/// Write an envelope with its keys in the order of the §5.2 examples (`t` first), so lines read
/// the way the spec shows them.
fn serialize_envelope<S: Serializer>(m: Map<String, Value>, s: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    const TREE: &[&str] = &["t", "surface", "id", "inst", "tree"];
    const OTHER: &[&str] = &[
        "t",
        "id",
        "manifest",
        "api",
        "locale",
        "steamLanguage",
        "layers",
        "settings",
        "memoryLimitMb",
        "utcOffsetMin",
        "utcOffsets",
        "ok",
        "v",
        "e",
        "m",
        "p",
        "ms",
        "level",
        "msg",
    ];
    let order = if m.contains_key("surface") { TREE } else { OTHER };
    let mut out = s.serialize_map(Some(m.len()))?;
    for k in order {
        if let Some(v) = m.get(*k) {
            out.serialize_entry(k, v)?;
        }
    }
    for (k, v) in &m {
        if !order.contains(&k.as_str()) {
            out.serialize_entry(k, v)?;
        }
    }
    out.end()
}

impl Serialize for HostToRuntime {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize_envelope(self.to_map(), s)
    }
}

impl<'de> Deserialize<'de> for HostToRuntime {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = Map::<String, Value>::deserialize(d)?;
        HostToRuntime::from_map(&m).map_err(serde::de::Error::custom)
    }
}

/// Runtime → host messages (§5.2), tagged by `"t"`.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeToHost {
    /// `{"t":"ready"}` after `main.js` evaluated and the plugin registered.
    Ready,
    /// `{"t":"call","id":7,"m":"storage.get","p":{"key":"x"}}`: broker call (§5.3).
    Call {
        /// Call id (echoed in `result`).
        id: u64,
        /// Broker method ([`crate::caps::METHODS`]).
        m: String,
        /// Params (`{}` when absent; anything else is decoded per method, `EINVAL` if not an
        /// object).
        p: Value,
    },
    /// `{"t":"reply","id":3,"ok":true,"v":…}`: answer to an `invoke`.
    Reply {
        /// The `invoke` id.
        id: u64,
        /// Value or error.
        outcome: Outcome,
    },
    /// `{"t":"tree","surface":"panel","id":"main","inst":4,"tree":…}`: a new tree for an open
    /// surface instance, or for a modal (`surface: "modal"`, `id` the modal id, no `inst`).
    Tree {
        /// Surface.
        surface: Surface,
        /// Contribution id, or the modal id.
        id: String,
        /// Surface instance (`None` exactly for modals).
        inst: Option<u64>,
        /// UI tree (§6), validated by the host.
        tree: Value,
    },
    /// `{"t":"timer.set","id":12,"ms":250}` (`ms` 0–2^31−1).
    TimerSet {
        /// Timer id chosen by the runtime.
        id: u64,
        /// Delay in milliseconds.
        ms: u64,
    },
    /// `{"t":"timer.clear","id":12}`.
    TimerClear {
        /// Timer id.
        id: u64,
    },
    /// `{"t":"log","level":"info","msg":"..."}`.
    Log {
        /// Level.
        level: LogLevel,
        /// Message (hostd cuts it to [`MAX_LOG_MSG_BYTES`]).
        msg: String,
    },
}

impl RuntimeToHost {
    /// Successful `reply`.
    pub fn reply_ok(id: u64, v: Value) -> Self {
        RuntimeToHost::Reply { id, outcome: Outcome::Ok(v) }
    }

    /// Failed `reply`.
    pub fn reply_err(id: u64, code: ErrorCode, message: impl Into<String>) -> Self {
        RuntimeToHost::Reply { id, outcome: Outcome::Err(RpcError::new(code, message)) }
    }

    fn to_map(&self) -> Map<String, Value> {
        let mut m = Map::new();
        let t = |m: &mut Map<String, Value>, t: &str| {
            m.insert("t".into(), Value::String(t.into()));
        };
        match self {
            RuntimeToHost::Ready => t(&mut m, "ready"),
            RuntimeToHost::Call { id, m: method, p } => {
                t(&mut m, "call");
                m.insert("id".into(), (*id).into());
                m.insert("m".into(), Value::String(method.clone()));
                m.insert("p".into(), p.clone());
            }
            RuntimeToHost::Reply { id, outcome } => {
                t(&mut m, "reply");
                m.insert("id".into(), (*id).into());
                outcome.put(&mut m);
            }
            RuntimeToHost::Tree { surface, id, inst, tree } => {
                t(&mut m, "tree");
                m.insert("surface".into(), Value::String(surface.as_str().into()));
                m.insert("id".into(), Value::String(id.clone()));
                if let Some(i) = inst {
                    m.insert("inst".into(), (*i).into());
                }
                m.insert("tree".into(), tree.clone());
            }
            RuntimeToHost::TimerSet { id, ms } => {
                t(&mut m, "timer.set");
                m.insert("id".into(), (*id).into());
                m.insert("ms".into(), (*ms).into());
            }
            RuntimeToHost::TimerClear { id } => {
                t(&mut m, "timer.clear");
                m.insert("id".into(), (*id).into());
            }
            RuntimeToHost::Log { level, msg } => {
                t(&mut m, "log");
                m.insert("level".into(), serde_json::to_value(level).unwrap_or(Value::Null));
                m.insert("msg".into(), Value::String(msg.clone()));
            }
        }
        m
    }

    fn from_map(v: &Map<String, Value>) -> Result<Self, String> {
        let (e, kind) = Env::new(v, "t")?;
        Ok(match kind {
            "ready" => {
                e.only(&["t"])?;
                RuntimeToHost::Ready
            }
            "call" => {
                e.only(&["t", "id", "m", "p"])?;
                RuntimeToHost::Call { id: e.id("id")?, m: e.string("m")?, p: e.params() }
            }
            "reply" => {
                e.only(&["t", "id", "ok", "v", "e"])?;
                RuntimeToHost::Reply { id: e.id("id")?, outcome: Outcome::take(v)? }
            }
            "tree" => {
                e.only(&["t", "surface", "id", "inst", "tree"])?;
                let surface: Surface = e.typed("surface")?;
                let inst = e.opt_id("inst")?;
                if surface.is_modal() == inst.is_some() {
                    return Err(if surface.is_modal() {
                        "`tree` message: a modal tree has no `inst`".into()
                    } else {
                        "`tree` message: missing `inst`".into()
                    });
                }
                RuntimeToHost::Tree { surface, id: e.string("id")?, inst, tree: e.get("tree")?.clone() }
            }
            "timer.set" => {
                e.only(&["t", "id", "ms"])?;
                let ms = e.id("ms")?;
                if ms > MAX_TIMER_MS {
                    return Err("`timer.set` message: `ms` must be at most 2^31 - 1".into());
                }
                RuntimeToHost::TimerSet { id: e.id("id")?, ms }
            }
            "timer.clear" => {
                e.only(&["t", "id"])?;
                RuntimeToHost::TimerClear { id: e.id("id")? }
            }
            "log" => {
                e.only(&["t", "level", "msg"])?;
                RuntimeToHost::Log { level: e.typed("level")?, msg: e.string("msg")? }
            }
            other => return Err(format!("unknown message type `{other}`")),
        })
    }
}

impl Serialize for RuntimeToHost {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        serialize_envelope(self.to_map(), s)
    }
}

impl<'de> Deserialize<'de> for RuntimeToHost {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let m = Map::<String, Value>::deserialize(d)?;
        RuntimeToHost::from_map(&m).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------------------------
// Invoke methods
// ---------------------------------------------------------------------------------------------

/// Names of the invoke methods (host → plugin), §5.2.
pub mod invoke_methods {
    /// `activate {settings}`
    pub const ACTIVATE: &str = "activate";
    /// `deactivate {}`
    pub const DEACTIVATE: &str = "deactivate";
    /// `render {surface, id, inst, ctx}` → UI tree
    pub const RENDER: &str = "render";
    /// `ui.event {surface, id, inst, handler, value}`
    pub const UI_EVENT: &str = "ui.event";
    /// `surface.closed {surface, id, inst}`
    pub const SURFACE_CLOSED: &str = "surface.closed";
    /// `event {name, payload}`
    pub const EVENT: &str = "event";
    /// `command {id, ctx}`
    pub const COMMAND: &str = "command";
    /// `menu {id, ctx}`
    pub const MENU: &str = "menu";
    /// `settings.changed {key, value, settings}`
    pub const SETTINGS_CHANGED: &str = "settings.changed";
    /// `backend.event {event, args}` (Phase D, §5.5)
    pub const BACKEND_EVENT: &str = "backend.event";
    /// `steam.callback {method, handle, args}` (Phase D, §7.2)
    pub const STEAM_CALLBACK: &str = "steam.callback";
    /// `layout {surface, id, inst, view, boxes, layer}` (Phase D, §6.8)
    pub const LAYOUT: &str = "layout";
    /// All invoke methods in §5.2 order.
    pub const ALL: &[&str] = &[
        ACTIVATE,
        DEACTIVATE,
        RENDER,
        UI_EVENT,
        SURFACE_CLOSED,
        EVENT,
        COMMAND,
        MENU,
        SETTINGS_CHANGED,
        BACKEND_EVENT,
        STEAM_CALLBACK,
        LAYOUT,
    ];
}

/// How long the host waits for the reply to an invoke (§5.2): `render` and `activate` 5 s,
/// `deactivate` 2 s, everything else 30 s (paused while a host dialog or modal of the plugin is
/// open). A timed-out invoke fails to its requester with `ETIMEDOUT`; it is not a crash.
pub fn invoke_timeout(method: &str) -> Duration {
    match method {
        invoke_methods::RENDER | invoke_methods::ACTIVATE => Duration::from_secs(5),
        invoke_methods::DEACTIVATE => Duration::from_secs(2),
        _ => Duration::from_secs(30),
    }
}

/// Is the invoke's timeout clock paused while a host dialog or modal of the plugin is open?
pub fn invoke_timeout_pauses(method: &str) -> bool {
    !matches!(method, invoke_methods::RENDER | invoke_methods::ACTIVATE | invoke_methods::DEACTIVATE)
}

/// A Steam app id: integer 1..4294967295 (§5.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct AppId(pub u32);

impl<'de> Deserialize<'de> for AppId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let n = u32::deserialize(d)?;
        if n == 0 {
            return Err(serde::de::Error::custom("appid must be at least 1"));
        }
        Ok(AppId(n))
    }
}

impl fmt::Display for AppId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// `ctx` of panels, Quick Access tabs and commands (§5.2): `{appid?}`, the game page on screen,
/// else the running game, else absent. Also the `ctx` renderers send in `surface.open` (§8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct FocusCtx {
    /// The focused app, if any.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub appid: Option<AppId>,
}

/// `ctx` of game-page sections and menus (§5.2): `{appid, name, isShortcut, installed}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct AppCtx {
    /// App id.
    pub appid: AppId,
    /// App name.
    pub name: String,
    /// A non-Steam shortcut.
    pub is_shortcut: bool,
    /// Installed on this device.
    pub installed: bool,
}

/// `ctx` of a route (§5.2, Phase D): the focus ctx and `params`, the values the `ui.navigate` path that opened it gave
/// the `:name` segments of the route's path (`{}` when there are none).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct RouteCtx {
    /// The focused app, if any.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub appid: Option<AppId>,
    /// The path's parameters by name.
    #[serde(default)]
    pub params: std::collections::BTreeMap<String, String>,
}

/// The `ctx` of a `render`: [`AppCtx`] for game-page sections, [`RouteCtx`] for routes, [`FocusCtx`] otherwise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderCtx {
    /// Game-page section.
    App(AppCtx),
    /// Panel or Quick Access tab.
    Focus(FocusCtx),
    /// Route (Phase D).
    Route(RouteCtx),
}

impl Serialize for RenderCtx {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            RenderCtx::App(c) => c.serialize(s),
            RenderCtx::Focus(c) => c.serialize(s),
            RenderCtx::Route(c) => c.serialize(s),
        }
    }
}

/// `activate` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivateParams {
    /// Current settings.
    pub settings: Map<String, Value>,
}

/// `render` params. Never sent for `modal`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RenderParams {
    /// Surface kind.
    pub surface: SurfaceKind,
    /// Contribution id.
    pub id: String,
    /// Surface instance.
    pub inst: u64,
    /// Context (shape by surface).
    pub ctx: RenderCtx,
    /// `elements` (Phase D, §6.8): the plugin may answer with element trees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub format: Option<TreeFormat>,
}

/// `render`'s `format` (Phase D, §5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TreeFormat {
    /// Element trees (§6.8).
    Elements,
}

/// `layout` params (Phase D, §6.8 rule 11): shim-l3's report for an `elements` instance, or its modal (no
/// `inst`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayoutParams {
    /// Surface (`modal` with the modal id).
    pub surface: Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance (`None` exactly for modals).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::opt_safe_int")]
    pub inst: Option<u64>,
    /// The CSS size of the window the mount is in.
    pub view: View,
    /// `[x, y, w, h, scrollLeft, scrollTop, scrollWidth, scrollHeight]` in CSS px by node `key`, for the boxes
    /// that changed (at most [`MAX_LAYOUT_BOXES`]).
    pub boxes: BTreeMap<String, [f64; 8]>,
    /// The key the host's layer shows, or `null`.
    #[serde(deserialize_with = "Option::deserialize")]
    pub layer: Option<String>,
}

/// At most this many boxes in one `layout` (§6.8 rule 11).
pub const MAX_LAYOUT_BOXES: usize = 2000;

impl LayoutParams {
    /// The rules serde does not check: `inst` exactly when not a modal, at most [`MAX_LAYOUT_BOXES`] boxes, each `key`
    /// a node `key` (1 to 64 bytes); so a report, merged ones too, stays well inside a line.
    pub fn check(&self) -> Result<(), String> {
        check_inst(self.surface, self.inst)?;
        if self.boxes.len() > MAX_LAYOUT_BOXES {
            return Err(format!("at most {MAX_LAYOUT_BOXES} boxes"));
        }
        if self.boxes.keys().any(|k| !(1..=crate::ui::elements::MAX_KEY_BYTES).contains(&k.len())) {
            return Err("a box's key is 1 to 64 bytes".into());
        }
        Ok(())
    }
}

/// `layout`'s `view`: a window's CSS size.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct View {
    /// Width.
    pub w: f64,
    /// Height.
    pub h: f64,
}

impl<'de> Deserialize<'de> for RenderParams {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            surface: SurfaceKind,
            id: String,
            #[serde(deserialize_with = "crate::strict::safe_int")]
            inst: u64,
            ctx: Value,
            #[serde(default, deserialize_with = "crate::strict::some")]
            format: Option<TreeFormat>,
        }
        let r = Raw::deserialize(d)?;
        let e = serde::de::Error::custom;
        let ctx = match r.surface {
            SurfaceKind::GamePageSection => RenderCtx::App(serde_json::from_value(r.ctx).map_err(e)?),
            SurfaceKind::Route => RenderCtx::Route(serde_json::from_value(r.ctx).map_err(e)?),
            _ => RenderCtx::Focus(serde_json::from_value(r.ctx).map_err(e)?),
        };
        Ok(RenderParams { surface: r.surface, id: r.id, inst: r.inst, ctx, format: r.format })
    }
}

/// Check the `surface`/`inst` pair: `inst` is present exactly when the surface is not a modal.
pub(crate) fn check_inst(surface: Surface, inst: Option<u64>) -> Result<(), &'static str> {
    match (surface.is_modal(), inst) {
        (true, Some(_)) => Err("a modal has no `inst`"),
        (false, None) => Err("missing `inst`"),
        _ => Ok(()),
    }
}

/// `ui.event` params.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UiEventParams {
    /// Surface (`modal` with the modal id).
    pub surface: Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance (`None` exactly for modals).
    pub inst: Option<u64>,
    /// Handler id from the tree (`h:<n>`).
    pub handler: HandlerId,
    /// New value (`onChange`/`onSubmit`/`onToggle`/`onIndexChange`); absent for `onClick`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
}

/// `ui.event` and `surface.closed` share the `{surface, id, inst?}` head.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawUiEvent {
    surface: Surface,
    id: String,
    #[serde(default, deserialize_with = "crate::strict::opt_safe_int")]
    inst: Option<u64>,
    handler: HandlerId,
    #[serde(default, deserialize_with = "crate::strict::some")]
    value: Option<Value>,
}

impl<'de> Deserialize<'de> for UiEventParams {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = RawUiEvent::deserialize(d)?;
        check_inst(r.surface, r.inst).map_err(serde::de::Error::custom)?;
        if let Some(v) = &r.value {
            crate::ui::elements::check_event_value(v).map_err(serde::de::Error::custom)?;
        }
        Ok(UiEventParams { surface: r.surface, id: r.id, inst: r.inst, handler: r.handler, value: r.value })
    }
}

/// `surface.closed` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SurfaceClosedParams {
    /// Surface (`modal` with the modal id).
    pub surface: Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance (`None` exactly for modals).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inst: Option<u64>,
}

impl<'de> Deserialize<'de> for SurfaceClosedParams {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            surface: Surface,
            id: String,
            #[serde(default, deserialize_with = "crate::strict::opt_safe_int")]
            inst: Option<u64>,
        }
        let r = Raw::deserialize(d)?;
        check_inst(r.surface, r.inst).map_err(serde::de::Error::custom)?;
        Ok(SurfaceClosedParams { surface: r.surface, id: r.id, inst: r.inst })
    }
}

/// `event` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EventParams {
    /// Event name ([`event_names`]).
    pub name: String,
    /// Payload (`{}` for events without data).
    pub payload: Value,
}

/// `command` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandParams {
    /// Command contribution id.
    pub id: String,
    /// Context (`{appid?}`).
    pub ctx: FocusCtx,
}

/// `menu` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuParams {
    /// Menu contribution id.
    pub id: String,
    /// Context (`{appid, name, isShortcut, installed}`).
    pub ctx: AppCtx,
}

/// `settings.changed` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SettingsChangedParams {
    /// Changed key.
    pub key: String,
    /// New value.
    pub value: Value,
    /// All settings after the change.
    pub settings: Map<String, Value>,
}

/// `backend.event` params (Phase D, §5.5): an event the backend emitted with `decky.emit`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendEventParams {
    /// The event name.
    pub event: String,
    /// Its arguments.
    pub args: Vec<Value>,
}

/// `steam.callback` params (Phase D, §7.2): a callback of a reviewed `Register*` method.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamCallbackParams {
    /// The `Register*` method (`Namespace.Method`).
    pub method: String,
    /// The handle hostd returned for the registration.
    #[serde(deserialize_with = "crate::strict::safe_int")]
    pub handle: u64,
    /// The callback's arguments, serialised as `steam.store.get` results.
    pub args: Vec<Value>,
}

/// A typed `invoke`.
#[derive(Debug, Clone, PartialEq)]
pub enum Invoke {
    /// `activate`
    Activate(ActivateParams),
    /// `deactivate`
    Deactivate,
    /// `render`
    Render(RenderParams),
    /// `ui.event`
    UiEvent(UiEventParams),
    /// `surface.closed`
    SurfaceClosed(SurfaceClosedParams),
    /// `event`
    Event(EventParams),
    /// `command`
    Command(CommandParams),
    /// `menu`
    Menu(MenuParams),
    /// `settings.changed`
    SettingsChanged(SettingsChangedParams),
    /// `backend.event` (Phase D)
    BackendEvent(BackendEventParams),
    /// `steam.callback` (Phase D)
    SteamCallback(SteamCallbackParams),
    /// `layout` (Phase D)
    Layout(LayoutParams),
}

/// Why an `invoke` could not be decoded (answer with `EINVAL`).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum InvokeError {
    /// Unknown method.
    #[error("unknown invoke method `{0}`")]
    UnknownMethod(String),
    /// Params do not match the method.
    #[error("invalid params for `{method}`: {reason}")]
    BadParams {
        /// Method.
        method: &'static str,
        /// Decoder message.
        reason: String,
    },
}

impl InvokeError {
    /// The error as a protocol error (`EINVAL`).
    pub fn to_rpc(&self) -> RpcError {
        RpcError::new(ErrorCode::Einval, self.to_string())
    }
}

fn decode_params<T: DeserializeOwned>(method: &'static str, p: Value) -> Result<T, InvokeError> {
    let bad = |reason: String| InvokeError::BadParams { method, reason };
    crate::strict::params_object(&p).map_err(|r| bad(r.into()))?;
    // Only the arguments a backend or Steam passes may hold null (plugin settings values never do).
    let nulls: &[NullRule] = match method {
        invoke_methods::BACKEND_EVENT | invoke_methods::STEAM_CALLBACK => &[NullRule::Below("/args")],
        invoke_methods::LAYOUT => &[NullRule::Below("/layer")],
        _ => &[],
    };
    crate::strict::check_nulls(&p, nulls).map_err(bad)?;
    serde_json::from_value(p).map_err(|e| bad(e.to_string()))
}

fn to_value<T: Serialize>(v: &T) -> Value {
    // Serializing these plain structs cannot fail (string keys, no custom errors).
    serde_json::to_value(v).unwrap_or_else(|_| empty_object())
}

impl Invoke {
    /// The method name.
    pub fn method(&self) -> &'static str {
        use invoke_methods as n;
        match self {
            Invoke::Activate(_) => n::ACTIVATE,
            Invoke::Deactivate => n::DEACTIVATE,
            Invoke::Render(_) => n::RENDER,
            Invoke::UiEvent(_) => n::UI_EVENT,
            Invoke::SurfaceClosed(_) => n::SURFACE_CLOSED,
            Invoke::Event(_) => n::EVENT,
            Invoke::Command(_) => n::COMMAND,
            Invoke::Menu(_) => n::MENU,
            Invoke::SettingsChanged(_) => n::SETTINGS_CHANGED,
            Invoke::BackendEvent(_) => n::BACKEND_EVENT,
            Invoke::SteamCallback(_) => n::STEAM_CALLBACK,
            Invoke::Layout(_) => n::LAYOUT,
        }
    }

    /// The params as JSON (`{}` for `deactivate`).
    pub fn params(&self) -> Value {
        match self {
            Invoke::Activate(p) => to_value(p),
            Invoke::Deactivate => empty_object(),
            Invoke::Render(p) => to_value(p),
            Invoke::UiEvent(p) => to_value(p),
            Invoke::SurfaceClosed(p) => to_value(p),
            Invoke::Event(p) => to_value(p),
            Invoke::Command(p) => to_value(p),
            Invoke::Menu(p) => to_value(p),
            Invoke::SettingsChanged(p) => to_value(p),
            Invoke::BackendEvent(p) => to_value(p),
            Invoke::SteamCallback(p) => to_value(p),
            Invoke::Layout(p) => to_value(p),
        }
    }

    /// Decode `m`/`p` of an `invoke` message.
    pub fn from_parts(m: &str, p: Value) -> Result<Invoke, InvokeError> {
        use invoke_methods as n;
        Ok(match m {
            n::ACTIVATE => Invoke::Activate(decode_params(n::ACTIVATE, p)?),
            n::DEACTIVATE => {
                let _: crate::rpc::broker::Empty = decode_params(n::DEACTIVATE, p)?;
                Invoke::Deactivate
            }
            n::RENDER => Invoke::Render(decode_params(n::RENDER, p)?),
            n::UI_EVENT => Invoke::UiEvent(decode_params(n::UI_EVENT, p)?),
            n::SURFACE_CLOSED => Invoke::SurfaceClosed(decode_params(n::SURFACE_CLOSED, p)?),
            n::EVENT => {
                let e: EventParams = decode_params(n::EVENT, p)?;
                HostEvent::from_parts(&e.name, e.payload.clone())
                    .map_err(|err| InvokeError::BadParams { method: n::EVENT, reason: err.to_string() })?;
                Invoke::Event(e)
            }
            n::COMMAND => Invoke::Command(decode_params(n::COMMAND, p)?),
            n::MENU => Invoke::Menu(decode_params(n::MENU, p)?),
            n::SETTINGS_CHANGED => Invoke::SettingsChanged(decode_params(n::SETTINGS_CHANGED, p)?),
            n::BACKEND_EVENT => Invoke::BackendEvent(decode_params(n::BACKEND_EVENT, p)?),
            n::STEAM_CALLBACK => {
                let c: SteamCallbackParams = decode_params(n::STEAM_CALLBACK, p)?;
                if !broker::is_steam_method_name(&c.method) {
                    return Err(InvokeError::BadParams { method: n::STEAM_CALLBACK, reason: "`method` must be `Namespace.Method`".into() });
                }
                Invoke::SteamCallback(c)
            }
            n::LAYOUT => {
                let l: LayoutParams = decode_params(n::LAYOUT, p)?;
                l.check().map_err(|reason| InvokeError::BadParams { method: n::LAYOUT, reason })?;
                Invoke::Layout(l)
            }
            other => return Err(InvokeError::UnknownMethod(other.to_owned())),
        })
    }

    /// The reply an invoke expects on success (§5.2): `render` replies with the tree, every other
    /// invoke with `{}`.
    pub fn replies_with_tree(&self) -> bool {
        matches!(self, Invoke::Render(_))
    }
}

// ---------------------------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------------------------

/// Names of host events (`event.name`, §5.2).
pub mod event_names {
    /// `app.started {appid}`
    pub const APP_STARTED: &str = "app.started";
    /// `app.stopped {appid}`
    pub const APP_STOPPED: &str = "app.stopped";
    /// `gamePage.opened {appid}`
    pub const GAME_PAGE_OPENED: &str = "gamePage.opened";
    /// `session.resume {}`
    pub const SESSION_RESUME: &str = "session.resume";
    /// `session.suspend {}`
    pub const SESSION_SUSPEND: &str = "session.suspend";
    /// `overlay.shown {}`
    pub const OVERLAY_SHOWN: &str = "overlay.shown";
    /// `overlay.hidden {}`
    pub const OVERLAY_HIDDEN: &str = "overlay.hidden";
    /// `battery.changed {percent, charging, ac}`
    pub const BATTERY_CHANGED: &str = "battery.changed";
    /// `power.ac {online}`
    pub const POWER_AC: &str = "power.ac";
    /// `steam.apps.running {appids}`
    pub const STEAM_APPS_RUNNING: &str = "steam.apps.running";
    /// `hardware.changed {knob, reason}` (Phase H)
    pub const HARDWARE_CHANGED: &str = "hardware.changed";
    /// All events in §5.2 order.
    pub const ALL: &[&str] = &[
        APP_STARTED,
        APP_STOPPED,
        GAME_PAGE_OPENED,
        SESSION_RESUME,
        SESSION_SUSPEND,
        OVERLAY_SHOWN,
        OVERLAY_HIDDEN,
        BATTERY_CHANGED,
        POWER_AC,
        STEAM_APPS_RUNNING,
        HARDWARE_CHANGED,
    ];
}

/// A typed host event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostEvent {
    /// A game started.
    AppStarted {
        /// App id.
        appid: AppId,
    },
    /// A game stopped.
    AppStopped {
        /// App id.
        appid: AppId,
    },
    /// A game page was opened in Steam (L2).
    GamePageOpened {
        /// App id.
        appid: AppId,
    },
    /// The device resumed.
    SessionResume,
    /// The device is suspending.
    SessionSuspend,
    /// The overlay was shown.
    OverlayShown,
    /// The overlay was hidden.
    OverlayHidden,
    /// Battery percent, charging state or external power changed.
    BatteryChanged {
        /// Charge, 0–100.
        percent: u8,
        /// Charging.
        charging: bool,
        /// External power online.
        ac: bool,
    },
    /// Mains/USB power went online or offline.
    PowerAc {
        /// Online.
        online: bool,
    },
    /// The set of running Steam apps (sent when the name enters the effective set, then on every
    /// change).
    AppsRunning {
        /// Running app ids (Home's shortcut never among them).
        appids: Vec<AppId>,
    },
    /// A hardware knob changed (Phase H, §11).
    HardwareChanged {
        /// Knob.
        knob: crate::hardware::Knob,
        /// Why.
        reason: crate::hardware::ChangeReason,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AppIdPayload {
    appid: AppId,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatteryPayload {
    percent: u8,
    charging: bool,
    ac: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PowerAcPayload {
    online: bool,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunningPayload {
    appids: Vec<AppId>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct HardwarePayload {
    knob: crate::hardware::Knob,
    reason: crate::hardware::ChangeReason,
}

impl HostEvent {
    /// Event name.
    pub const fn name(&self) -> &'static str {
        use event_names as n;
        match self {
            HostEvent::AppStarted { .. } => n::APP_STARTED,
            HostEvent::AppStopped { .. } => n::APP_STOPPED,
            HostEvent::GamePageOpened { .. } => n::GAME_PAGE_OPENED,
            HostEvent::SessionResume => n::SESSION_RESUME,
            HostEvent::SessionSuspend => n::SESSION_SUSPEND,
            HostEvent::OverlayShown => n::OVERLAY_SHOWN,
            HostEvent::OverlayHidden => n::OVERLAY_HIDDEN,
            HostEvent::BatteryChanged { .. } => n::BATTERY_CHANGED,
            HostEvent::PowerAc { .. } => n::POWER_AC,
            HostEvent::AppsRunning { .. } => n::STEAM_APPS_RUNNING,
            HostEvent::HardwareChanged { .. } => n::HARDWARE_CHANGED,
        }
    }

    /// Event payload (`{}` for events without data).
    pub fn payload(&self) -> Value {
        match self {
            HostEvent::AppStarted { appid } | HostEvent::AppStopped { appid } | HostEvent::GamePageOpened { appid } => {
                to_value(&AppIdPayload { appid: *appid })
            }
            HostEvent::BatteryChanged { percent, charging, ac } => {
                to_value(&BatteryPayload { percent: *percent, charging: *charging, ac: *ac })
            }
            HostEvent::PowerAc { online } => to_value(&PowerAcPayload { online: *online }),
            HostEvent::AppsRunning { appids } => to_value(&RunningPayload { appids: appids.clone() }),
            HostEvent::HardwareChanged { knob, reason } => to_value(&HardwarePayload { knob: *knob, reason: *reason }),
            _ => empty_object(),
        }
    }

    /// The `event` invoke delivering this event.
    pub fn to_invoke(&self) -> Invoke {
        Invoke::Event(EventParams { name: self.name().to_owned(), payload: self.payload() })
    }

    /// Decode an event from its name and payload.
    pub fn from_parts(name: &str, payload: Value) -> Result<HostEvent, InvokeError> {
        use event_names as n;
        let appid = |m: &'static str, p: Value| decode_params::<AppIdPayload>(m, p).map(|a| a.appid);
        let empty = |m: &'static str, p: Value| decode_params::<crate::rpc::broker::Empty>(m, p).map(|_| ());
        Ok(match name {
            n::APP_STARTED => HostEvent::AppStarted { appid: appid(n::APP_STARTED, payload)? },
            n::APP_STOPPED => HostEvent::AppStopped { appid: appid(n::APP_STOPPED, payload)? },
            n::GAME_PAGE_OPENED => HostEvent::GamePageOpened { appid: appid(n::GAME_PAGE_OPENED, payload)? },
            n::SESSION_RESUME => {
                empty(n::SESSION_RESUME, payload)?;
                HostEvent::SessionResume
            }
            n::SESSION_SUSPEND => {
                empty(n::SESSION_SUSPEND, payload)?;
                HostEvent::SessionSuspend
            }
            n::OVERLAY_SHOWN => {
                empty(n::OVERLAY_SHOWN, payload)?;
                HostEvent::OverlayShown
            }
            n::OVERLAY_HIDDEN => {
                empty(n::OVERLAY_HIDDEN, payload)?;
                HostEvent::OverlayHidden
            }
            n::BATTERY_CHANGED => {
                let b: BatteryPayload = decode_params(n::BATTERY_CHANGED, payload)?;
                if b.percent > 100 {
                    return Err(InvokeError::BadParams { method: n::BATTERY_CHANGED, reason: "percent > 100".into() });
                }
                HostEvent::BatteryChanged { percent: b.percent, charging: b.charging, ac: b.ac }
            }
            n::POWER_AC => {
                let p: PowerAcPayload = decode_params(n::POWER_AC, payload)?;
                HostEvent::PowerAc { online: p.online }
            }
            n::STEAM_APPS_RUNNING => {
                let p: RunningPayload = decode_params(n::STEAM_APPS_RUNNING, payload)?;
                HostEvent::AppsRunning { appids: p.appids }
            }
            n::HARDWARE_CHANGED => {
                let p: HardwarePayload = decode_params(n::HARDWARE_CHANGED, payload)?;
                HostEvent::HardwareChanged { knob: p.knob, reason: p.reason }
            }
            other => return Err(InvokeError::UnknownMethod(other.to_owned())),
        })
    }
}

#[cfg(test)]
mod tests;
