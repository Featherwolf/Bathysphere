// SPDX-License-Identifier: MIT
//! Typed params and results of every broker method (§5.3).
//!
//! Each method has a marker type implementing [`BrokerMethod`], so the broker can write
//! `let p = parse_params::<methods::StorageSet>(&call_p)?;` and the runtime/tests can build calls with the
//! same types. [`parse_params`] is strict and does every check that needs no host state:
//!
//! * params are an object (`EINVAL` otherwise; an absent `p` reads as `{}`);
//! * unknown fields, wrong types and `null` (except where §5.3 writes `null`/`|null`) are `EINVAL`;
//! * per-field limits of §5.3 and §5.4 ([`Validate`]): lengths, ranges, URL, header, path and glob
//!   syntax are `EINVAL`, inline payloads over 768 KiB and oversized storage/secret values
//!   `EQUOTA`.
//!
//! Permission, layer, rate, quota, activation and allowlist checks need host state and are the
//! broker's (see [`crate::caps`], [`crate::callable`], [`crate::launch_options`]).
//! Methods that return nothing return `{}` ([`Empty`]).

use std::collections::{BTreeMap, HashSet};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{AppId, ErrorCode, RpcError, MAX_INLINE_PAYLOAD_BYTES};
use crate::launch_options::LaunchWarning;
use crate::layers::LayerFlags;
use crate::manifest::{Manifest, PluginId, Surface, SurfaceKind};
use crate::rules;
use crate::strict::NullRule;

/// Limits the broker enforces (§3.3, §5.3, §5.4).
pub mod limits {
    /// `storage`: all keys and values of a plugin, 1 MiB.
    pub const STORAGE_QUOTA_BYTES: u64 = 1024 * 1024;
    /// `storage`: one value as compact JSON, 512 KiB.
    pub const STORAGE_VALUE_MAX_BYTES: usize = 512 * 1024;
    /// `storage`/`secrets` keys: 1–256 bytes.
    pub const KEY_MAX_BYTES: usize = 256;
    /// `secrets`: one value, 64 KiB.
    pub const SECRET_VALUE_MAX_BYTES: usize = 64 * 1024;
    /// `secrets`: all values of a plugin, 1 MiB.
    pub const SECRETS_QUOTA_BYTES: u64 = 1024 * 1024;
    /// `files.plugin`: 50 MiB per plugin (`saveTo` files included).
    pub const FILES_QUOTA_BYTES: u64 = 50 * 1024 * 1024;
    /// `fs.home.read` and `plugin.asset.read`: files over 512 KiB are `EQUOTA`.
    pub const HOME_READ_MAX_BYTES: u64 = 512 * 1024;
    /// `plugin.asset.read`: files over 512 KiB are `EQUOTA`.
    pub const ASSET_READ_MAX_BYTES: u64 = 512 * 1024;
    /// `notifications`: at most 1 toast per second …
    pub const TOASTS_PER_SECOND: u32 = 1;
    /// … and 10 per minute.
    pub const TOASTS_PER_MINUTE: u32 = 10;
    /// `toasts.show` default duration.
    pub const TOAST_DEFAULT_MS: u32 = 4000;
    /// `steam.artwork.set`: png/jpg ≤ 10 MiB.
    pub const ARTWORK_MAX_BYTES: u64 = 10 * 1024 * 1024;
    /// `steam.movies.set`: the largest video.
    pub const MOVIE_MAX_BYTES: u64 = 50 * 1024 * 1024;
    /// `clipboard.write`: text ≤ 64 KiB.
    pub const CLIPBOARD_MAX_BYTES: usize = 64 * 1024;
    /// `net.fetch` request body ≤ 768 KiB encoded (the inline rule).
    pub const FETCH_REQUEST_MAX_BYTES: usize = super::MAX_INLINE_PAYLOAD_BYTES;
    /// `net.fetch` response body ≤ 5 MiB after decoding.
    pub const FETCH_RESPONSE_MAX_BYTES: usize = 5 * 1024 * 1024;
    /// `net.fetch` with `saveTo`: the saved body ≤ 50 MiB after decoding (the `files/` quota).
    pub const FETCH_SAVED_MAX_BYTES: usize = 50 * 1024 * 1024;
    /// `net.fetch` default timeout.
    pub const FETCH_DEFAULT_TIMEOUT_MS: u32 = 15_000;
    /// `net.fetch` maximum timeout.
    pub const FETCH_MAX_TIMEOUT_MS: u32 = 30_000;
    /// `net.fetch`: at most 64 request headers …
    pub const FETCH_MAX_HEADERS: usize = 64;
    /// … of at most 16 KiB (names and values).
    pub const FETCH_MAX_HEADER_BYTES: usize = 16 * 1024;
    /// `net.fetch` methods.
    pub const FETCH_METHODS: &[&str] = &["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE"];
    /// Request headers from the plugin that the host drops (ASCII case-insensitive; plus every
    /// `Proxy-*`).
    pub const FETCH_DROPPED_HEADERS: &[&str] = &[
        "host",
        "connection",
        "cookie",
        "accept-encoding",
        "content-length",
        "transfer-encoding",
        "te",
        "upgrade",
        "keep-alive",
        "user-agent",
    ];
    /// Dropped header prefix.
    pub const FETCH_DROPPED_HEADER_PREFIX: &str = "proxy-";
    /// `steam.gamefiles.read`: at most 256 KiB per read (default too).
    pub const GAMEFILES_READ_MAX_BYTES: u64 = 256 * 1024;
    /// `steam.gamefiles.find`: depth 1–10 (default 10).
    pub const GAMEFILES_MAX_DEPTH: u32 = 10;
    /// `steam.gamefiles.find`: 1–20,000 entries visited (default 20,000).
    pub const GAMEFILES_MAX_ENTRIES: u32 = 20_000;
    /// `steam.gamefiles.find`: 5 s walk limit.
    pub const GAMEFILES_FIND_TIME_LIMIT_MS: u64 = 5000;
    /// `steam.gamefiles.*` paths: at most 1,024 bytes.
    pub const GAMEFILES_PATH_MAX_BYTES: usize = 1024;
    /// `steam.gamefiles.fileVersion`: the host parser reads at most the first 16 MiB.
    pub const PE_PARSE_MAX_BYTES: u64 = 16 * 1024 * 1024;
    /// `steam.call` / `steam.store.get` time out after 5 s.
    pub const STEAM_CALL_TIMEOUT_MS: u64 = 5000;
    /// `steam.call` args: at most 16.
    pub const STEAM_CALL_MAX_ARGS: usize = 16;
    /// (Phase D, §7.2) A plugin holds at most this many registrations at a time (`EQUOTA`) …
    pub const STEAM_REGISTRATIONS_MAX: usize = 64;
    /// … and gets at most this many `steam.callback` invokes a second (more wait, in order) …
    pub const STEAM_CALLBACKS_PER_SECOND: usize = 10;
    /// … with at most this many waiting, the oldest dropped when more come; the shim keeps as many per registration.
    pub const STEAM_CALLBACKS_QUEUED: usize = 32;
    /// A write runs within this long of a user activation of the plugin when none of its surfaces is open (§7.2).
    pub const STEAM_WRITE_ACTIVATION_MS: u64 = 2000;
    /// Serialising in Steam: results ≤ 256 KiB …
    pub const STEAM_RESULT_MAX_BYTES: usize = 256 * 1024;
    /// … at most 20,000 values visited …
    pub const STEAM_RESULT_MAX_VALUES: usize = 20_000;
    /// … depth ≤ 8 …
    pub const STEAM_RESULT_MAX_DEPTH: usize = 8;
    /// … in slices of at most 20 ms.
    pub const STEAM_SERIALIZE_SLICE_MS: u64 = 20;
    /// `session.env.read`: values over 4 KiB are left out.
    pub const ENV_VALUE_MAX_BYTES: usize = 4096;
    /// `steam.apps.launchOptions.set`: a result over 4,096 bytes is `EINVAL`.
    pub const LAUNCH_OPTIONS_MAX_BYTES: usize = 4096;
    /// `steam.apps.launchOptions.set` reads the options back within 2 s.
    pub const LAUNCH_OPTIONS_READBACK_MS: u64 = 2000;
    /// Host dialogs: `title` 1–80 chars.
    pub const DIALOG_TITLE_MAX_CHARS: usize = 80;
    /// Host dialogs: `body` 1 B–4 KiB.
    pub const DIALOG_BODY_MAX_BYTES: usize = 4096;
    /// Host dialogs: at most 32 `lines` …
    pub const DIALOG_MAX_LINES: usize = 32;
    /// `ui.styles`: at most 64 sheets (Phase D, §5.3).
    pub const STYLE_SHEETS_MAX: usize = 64;
    /// … of at most 200 chars.
    pub const DIALOG_LINE_MAX_CHARS: usize = 200;
    /// Host dialogs: `ok`/`cancel` 1–32 chars.
    pub const DIALOG_BUTTON_MAX_CHARS: usize = 32;
    /// Broker rate limit: token bucket refill per second, per plugin (§4).
    pub const CALLS_PER_SECOND: u32 = 50;
    /// Broker rate limit: bucket size.
    pub const CALL_BURST: u32 = 200;
    /// `actions.run`: stdout and stderr are each cut at 64 KiB (`truncated`).
    pub const ACTION_OUTPUT_MAX_BYTES: usize = 64 * 1024;
}

/// A broker method: its name and param/result types. Implemented by the marker types in
/// [`methods`].
pub trait BrokerMethod {
    /// Method name (`call.m`).
    const NAME: &'static str;
    /// Params (`call.p`).
    type Params: Serialize + DeserializeOwned + Validate;
    /// Result (`result.v`).
    type Result: Serialize + DeserializeOwned;
}

/// Checks on decoded params that need no host state.
pub trait Validate {
    /// `Ok` when the params obey every static rule of their method.
    fn validate(&self) -> Result<(), RpcError> {
        Ok(())
    }
}

fn inval(method: &str, msg: impl std::fmt::Display) -> RpcError {
    RpcError::new(ErrorCode::Einval, format!("invalid params for `{method}`: {msg}"))
}

/// Decode `call.p` for method `M`: an object (absent `p` is `{}` at the envelope), no `null`
/// except where §5.3 allows it, no unknown or mistyped field, every static limit ([`Validate`]).
pub fn parse_params<M: BrokerMethod>(p: &Value) -> Result<M::Params, RpcError> {
    crate::strict::params_object(p).map_err(|e| inval(M::NAME, e))?;
    crate::strict::check_nulls(p, param_null_rules(M::NAME)).map_err(|e| inval(M::NAME, e))?;
    let params: M::Params = serde_json::from_value(p.clone()).map_err(|e| inval(M::NAME, e))?;
    params.validate().map_err(|e| RpcError::new(e.code, format!("invalid params for `{}`: {}", M::NAME, e.message)))?;
    Ok(params)
}

/// Encode a result for method `M`.
pub fn result_value<M: BrokerMethod>(r: &M::Result) -> Result<Value, RpcError> {
    serde_json::to_value(r).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))
}

/// Where `null` is allowed in params (SPEC Conventions).
pub fn param_null_rules(method: &str) -> &'static [NullRule] {
    match method {
        "storage.set" => &[NullRule::Below("/value")],
        "steam.apps.launchOptions.set" => &[NullRule::Children("/vars")],
        "backend.call" => &[NullRule::Below("/args"), NullRule::Below("/kwargs")],
        // The tree is checked by the UI validator (`progress.value` may be null).
        "ui.modal.open" => &[NullRule::Tree("/tree")],
        _ => &[],
    }
}

/// Where `null` is allowed in results.
pub fn result_null_rules(method: &str) -> &'static [NullRule] {
    match method {
        "storage.get" | "steam.call" | "steam.store.get" | "backend.call" => &[NullRule::Anywhere],
        "secrets.get" | "steam.apps.current" | "steam.user.current" | "steam.gamefiles.fileVersion" => &[NullRule::Root],
        "system.info" => &[NullRule::Below("/battery")],
        "system.hardware.get" => &[NullRule::Field("provider")],
        "system.profiles.get" => &[NullRule::Field("rule")],
        _ => &[],
    }
}

/// `{}`: params of methods that take none, result of methods that return nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

impl Validate for Empty {}
impl Validate for Map<String, Value> {}

/// Text encoding of a byte payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Encoding {
    /// UTF-8 text (default; invalid sequences in file bytes become U+FFFD).
    #[default]
    Utf8,
    /// Base64 (standard alphabet, padded).
    Base64,
}

/// Is `data` acceptable in `encoding` (valid base64, or the empty string)?
fn check_encoded(method: &str, field: &str, data: &str, enc: Option<Encoding>) -> Result<(), RpcError> {
    if data.len() > MAX_INLINE_PAYLOAD_BYTES {
        return Err(RpcError::new(ErrorCode::Equota, format!("`{field}` is over the 768 KiB inline limit")));
    }
    if enc == Some(Encoding::Base64) && !data.is_empty() && !rules::is_base64(data) {
        return Err(inval(method, format!("`{field}` is not padded standard base64")));
    }
    Ok(())
}

fn check_path(field: &str, p: &str) -> Result<(), RpcError> {
    rules::check_rel_path(p).map_err(|e| RpcError::invalid(format!("`{field}` {e}")))
}

fn chars_between(field: &str, s: &str, min: usize, max: usize) -> Result<(), RpcError> {
    let n = rules::char_len(s);
    if n < min || n > max {
        return Err(RpcError::invalid(format!("`{field}` must be {min} to {max} characters")));
    }
    Ok(())
}

fn in_range<T: PartialOrd + std::fmt::Display>(field: &str, v: Option<T>, lo: T, hi: T) -> Result<(), RpcError> {
    match v {
        Some(v) if v < lo || v > hi => Err(RpcError::invalid(format!("`{field}` must be from {lo} to {hi}"))),
        _ => Ok(()),
    }
}

/// `storage`/`secrets` keys: 1–256 bytes, no control characters.
pub fn check_key(key: &str) -> Result<(), RpcError> {
    if key.is_empty() || key.len() > limits::KEY_MAX_BYTES {
        return Err(RpcError::invalid("keys are 1 to 256 bytes"));
    }
    if rules::has_control(key) {
        return Err(RpcError::invalid("keys must not contain control characters"));
    }
    Ok(())
}

/// `plugin.info` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PluginInfo {
    /// Plugin id.
    pub id: PluginId,
    /// Installed version.
    pub version: String,
    /// Always [`VIRTUAL_DATA_DIR`]: the plugin never sees host paths.
    #[serde(deserialize_with = "de_virtual_dir")]
    pub data_dir: String,
    /// Layers on for this plugin now (declared, enabled, healthy).
    pub layers: LayerFlags,
}

/// The `dataDir` value of `plugin.info`.
pub const VIRTUAL_DATA_DIR: &str = "(virtual)";

fn de_virtual_dir<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let s = String::deserialize(d)?;
    if s == VIRTUAL_DATA_DIR {
        Ok(s)
    } else {
        Err(serde::de::Error::custom("`dataDir` is always \"(virtual)\""))
    }
}

/// `plugin.asset.read` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetReadParams {
    /// Package path.
    pub path: String,
    /// Result encoding (default utf8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
}

impl Validate for AssetReadParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_path("path", &self.path)
    }
}

/// May `plugin.asset.read` read package path `path` (§5.3): files under `assets/` and `i18n/`,
/// plus `README.md`, `CHANGELOG.md` and `LICENSE` (anything else → `EPERM`)?
pub fn asset_readable(path: &str) -> bool {
    rules::is_package_path(path)
        && (path.starts_with("assets/") || path.starts_with("i18n/") || ["README.md", "CHANGELOG.md", "LICENSE"].contains(&path))
}

/// `events.subscribe` params (the full runtime subscription set; `[]` clears it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscribeParams {
    /// Event names ([`crate::rpc::event_names`]).
    pub names: Vec<String>,
}

impl Validate for SubscribeParams {
    fn validate(&self) -> Result<(), RpcError> {
        for n in &self.names {
            crate::caps::event_spec(n).map_err(|e| RpcError::invalid(e.to_string()))?;
        }
        Ok(())
    }
}

/// `{key}` params (`storage.get/delete`, `secrets.get/delete`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyParams {
    /// Key.
    pub key: String,
}

impl Validate for KeyParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_key(&self.key)
    }
}

/// `storage.set` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageSetParams {
    /// Key.
    pub key: String,
    /// Any JSON value (`null` included).
    pub value: Value,
}

impl Validate for StorageSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_key(&self.key)?;
        let n = serde_json::to_vec(&self.value).map(|b| b.len()).unwrap_or(usize::MAX);
        if n > limits::STORAGE_VALUE_MAX_BYTES {
            return Err(RpcError::new(ErrorCode::Equota, "one value is at most 512 KiB as compact JSON"));
        }
        Ok(())
    }
}

/// `secrets.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretSetParams {
    /// Key.
    pub key: String,
    /// Secret text.
    pub value: String,
}

impl Validate for SecretSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_key(&self.key)?;
        if self.value.len() > limits::SECRET_VALUE_MAX_BYTES {
            return Err(RpcError::new(ErrorCode::Equota, "secret values are at most 64 KiB"));
        }
        Ok(())
    }
}

/// `fs.read` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FsReadParams {
    /// Path relative to the plugin's `files/` dir.
    pub path: String,
    /// Result encoding (default utf8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
    /// First byte (default 0; at or past the end → `""`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    /// Bytes to read, ≥ 1 (default: to the end).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length: Option<u64>,
}

impl Validate for FsReadParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_path("path", &self.path)?;
        in_range("length", self.length, 1, u64::MAX)
    }
}

/// `fs.write` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FsWriteParams {
    /// Path relative to the plugin's `files/` dir.
    pub path: String,
    /// Content in `encoding`.
    pub data: String,
    /// Encoding of `data` (default utf8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
    /// Append instead of replacing (no atomic rename).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append: Option<bool>,
}

impl Validate for FsWriteParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_path("path", &self.path)?;
        check_encoded("fs.write", "data", &self.data, self.encoding)
    }
}

/// `fs.list` params.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FsListParams {
    /// Directory relative to `files/` (default: `files/` itself).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl Validate for FsListParams {
    fn validate(&self) -> Result<(), RpcError> {
        self.path.as_deref().map_or(Ok(()), |p| check_path("path", p))
    }
}

/// `{path}` params (`fs.delete`, `fs.stat`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FsPathParams {
    /// Path relative to `files/`.
    pub path: String,
}

impl Validate for FsPathParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_path("path", &self.path)
    }
}

/// `fs.home.stat` params: the path must equal a manifest `homeRead` entry byte for byte (else
/// `EPERM`, checked by the broker).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomePathParams {
    /// A manifest `homeRead` entry.
    pub path: String,
}

impl Validate for HomePathParams {}

/// One `fs.list` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FsEntry {
    /// File name.
    pub name: String,
    /// Is a directory.
    pub dir: bool,
    /// Size in bytes (0 for directories).
    pub size: u64,
}

/// `fs.stat`, `fs.home.stat`, `steam.gamefiles.stat` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FsStat {
    /// Is a directory.
    pub dir: bool,
    /// Size in bytes.
    pub size: u64,
    /// Modification time, Unix milliseconds.
    pub modified_ms: u64,
}

/// `fs.home.read` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HomeReadParams {
    /// A manifest `homeRead` entry, byte for byte.
    pub path: String,
    /// Read at most this many bytes, 1–524,288 (default: the whole file).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// Result encoding (default utf8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
}

impl Validate for HomeReadParams {
    fn validate(&self) -> Result<(), RpcError> {
        in_range("maxBytes", self.max_bytes, 1, limits::HOME_READ_MAX_BYTES)
    }
}

/// `toasts.show` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ToastParams {
    /// Title, 1–64 chars.
    pub title: String,
    /// Body, ≤ 300 chars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// How long to show it, 1,000–10,000 ms (default 4,000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u32>,
}

impl Validate for ToastParams {
    fn validate(&self) -> Result<(), RpcError> {
        chars_between("title", &self.title, 1, 64)?;
        if let Some(b) = &self.body {
            chars_between("body", b, 0, 300)?;
        }
        in_range("durationMs", self.duration_ms, 1000, 10_000)
    }
}

/// `net.fetch` params (§5.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FetchParams {
    /// `https://` URL on an allowed host.
    pub url: String,
    /// HTTP method (default GET).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    /// Request headers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headers: Option<BTreeMap<String, String>>,
    /// Request body in `bodyEncoding`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// Encoding of `body` (default utf8).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_encoding: Option<Encoding>,
    /// Timeout, 1–30,000 ms (default 15 s).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u32>,
    /// Stream the body to this path under `files/` (needs `files.plugin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub save_to: Option<String>,
}

/// Is `name` an RFC 9110 token of 1–256 characters (`` ^[!#$%&'*+.^_`|~0-9A-Za-z-]{1,256}$ ``)?
pub fn is_header_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 256 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+.^_`|~-".contains(&b))
}

/// Is `value` visible ASCII, space and tab only (no CR, LF or NUL)?
pub fn is_header_value(value: &str) -> bool {
    value.bytes().all(|b| (0x20..=0x7e).contains(&b) || b == b'\t')
}

/// Does the host drop this request header (§5.4)?
pub fn header_dropped(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    limits::FETCH_DROPPED_HEADERS.contains(&l.as_str()) || l.starts_with(limits::FETCH_DROPPED_HEADER_PREFIX)
}

impl Validate for FetchParams {
    fn validate(&self) -> Result<(), RpcError> {
        fetch_url(&self.url)?;
        if let Some(m) = &self.method {
            if !limits::FETCH_METHODS.contains(&m.as_str()) {
                return Err(RpcError::invalid("`method` must be GET, HEAD, POST, PUT, PATCH or DELETE"));
            }
        }
        if let Some(h) = &self.headers {
            if h.len() > limits::FETCH_MAX_HEADERS {
                return Err(RpcError::invalid("at most 64 headers"));
            }
            let total: usize = h.iter().map(|(k, v)| k.len() + v.len()).sum();
            if total > limits::FETCH_MAX_HEADER_BYTES {
                return Err(RpcError::invalid("headers are at most 16 KiB"));
            }
            let mut seen = HashSet::new();
            for (k, v) in h {
                if k.starts_with(':') {
                    return Err(RpcError::invalid("pseudo-headers come only from the URL"));
                }
                if !is_header_name(k) {
                    return Err(RpcError::invalid(format!("header name `{k}` is not an RFC 9110 token")));
                }
                if !is_header_value(v) {
                    return Err(RpcError::invalid(format!("header `{k}` has a value with CR, LF, NUL or non-ASCII")));
                }
                if !seen.insert(k.to_ascii_lowercase()) {
                    return Err(RpcError::invalid(format!("header `{k}` given twice")));
                }
            }
        }
        if let Some(b) = &self.body {
            check_encoded("net.fetch", "body", b, self.body_encoding)?;
        }
        in_range("timeoutMs", self.timeout_ms, 1, limits::FETCH_MAX_TIMEOUT_MS)?;
        if let Some(p) = &self.save_to {
            check_path("saveTo", p)?;
        }
        Ok(())
    }
}

/// Parse a `net.fetch` URL (§5.4): `https://`, ≤ 2,048 bytes, no userinfo, port 443 only (an
/// explicit `:443` is accepted). Returns the lowercased host.
pub fn fetch_url(url: &str) -> Result<String, RpcError> {
    let u = rules::parse_web_url(url, rules::MAX_WEB_URL_BYTES).map_err(|e| RpcError::invalid(format!("`url`: {e}")))?;
    if u.port.is_some_and(|p| p != 443) {
        return Err(RpcError::invalid("`url`: only port 443"));
    }
    Ok(u.host)
}

/// May the plugin fetch `url` (§5.4)? The host must equal a manifest `network` host or a
/// non-group `media` host (ASCII case-insensitive, no subdomains), and a `when` host is allowed
/// only while its toggle is on ([`Manifest::toggle_on`]: its value in `settings`, or its default
/// when `settings` does not hold it). `EINVAL` for a bad URL, `EPERM` otherwise.
pub fn check_fetch_target(m: &Manifest, settings: &Map<String, Value>, url: &str) -> Result<String, RpcError> {
    let host = fetch_url(url)?;
    if let Some(n) = m.network.iter().find(|n| n.host == host) {
        if let Some(w) = &n.when {
            if !m.toggle_on(settings, w) {
                return Err(RpcError::new(ErrorCode::Eperm, format!("`{host}` is allowed only while setting `{w}` is on")));
            }
        }
        return Ok(host);
    }
    if m.media.hosts().contains(&host.as_str()) {
        return Ok(host);
    }
    Err(RpcError::new(ErrorCode::Eperm, format!("`{host}` is not in the manifest's network hosts")))
}

/// `net.fetch` `saved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Saved {
    /// The `saveTo` path.
    pub path: String,
    /// Bytes written.
    pub size: u64,
}

/// `net.fetch` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FetchResponse {
    /// HTTP status (3xx are returned, not followed).
    pub status: u16,
    /// Response headers (lowercase names, repeated headers joined with `", "`, no `set-cookie`).
    pub headers: BTreeMap<String, String>,
    /// Body in `bodyEncoding` (`""` when saved).
    pub body: String,
    /// `utf8` when the body is valid UTF-8 text, else `base64`.
    pub body_encoding: Encoding,
    /// Where the body went, when `saveTo` was given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<Saved>,
}

/// `steam.apps.list` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppsListParams {
    /// Only installed apps (default false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_only: Option<bool>,
}

impl Validate for AppsListParams {}

/// One `steam.apps.list` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppSummary {
    /// App id.
    pub appid: AppId,
    /// Name.
    pub name: String,
    /// Installed on this device (always true for shortcuts).
    pub installed: bool,
    /// Bytes on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_on_disk: Option<u64>,
    /// Last played, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<u64>,
    /// Total playtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime_minutes: Option<u64>,
}

/// `steam.apps.library` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LibraryParams {
    /// The page after this app id (the first page without it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<AppId>,
}

impl Validate for LibraryParams {}

/// Most games in one `steam.apps.library` page.
pub const LIBRARY_PAGE_GAMES: usize = 500;

/// One game of the signed-in user's library as Steam's client holds it (`steam.apps.library`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LibraryGame {
    /// App id.
    pub appid: AppId,
    /// Steam's name.
    pub name: String,
    /// Installed on this device.
    pub installed: bool,
    /// Store tag ids, strongest first (at most 32).
    pub tags: Vec<u32>,
    /// Percent of positive reviews, when the store has a score.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_pct: Option<u8>,
    /// Steam Deck rating: 0 unknown, 1 unsupported, 2 playable, 3 verified.
    pub deck: u8,
    /// Needs a VR headset.
    pub vr_only: bool,
    /// Shared with the user through Steam Family, not their own.
    pub shared: bool,
    /// In the user's hidden collection.
    pub hidden: bool,
    /// When the user got it, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<u64>,
    /// Last played, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<u64>,
    /// Total playtime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playtime_minutes: Option<u64>,
    /// The portrait cover on Steam's image server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
}

/// One `steam.apps.library` page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LibraryPage {
    /// Games by app id, at most [`LIBRARY_PAGE_GAMES`].
    pub games: Vec<LibraryGame>,
    /// The name of each tag of these games in Steam's language, by tag id.
    pub tag_names: BTreeMap<String, String>,
    /// Pass as `after` for the next page; absent on the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<AppId>,
}

/// Is `u` a portrait cover on Steam's image server?
pub fn is_steam_cover(u: &str) -> bool {
    let Some(rest) = u.strip_prefix("https://") else { return false };
    let host = rest.split('/').next().unwrap_or_default();
    u.len() <= 512
        && !u.bytes().any(|b| b.is_ascii_control() || b == b' ')
        && (host.ends_with(".steamstatic.com") || host == "steamcdn-a.akamaihd.net")
        && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
}

/// A character a name or line may not hold: a control, a line or paragraph separator, or one that reorders or hides
/// text (the format characters a name could use against its reader).
fn hides(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}')
}

impl Validate for LibraryPage {
    fn validate(&self) -> Result<(), RpcError> {
        let bad = |m: &str| Err(RpcError::invalid(format!("library page: {m}")));
        if self.games.len() > LIBRARY_PAGE_GAMES || self.tag_names.len() > 4096 {
            return bad("too many games or tags");
        }
        if self.games.windows(2).any(|w| w[0].appid >= w[1].appid) {
            return bad("games not in app id order");
        }
        for g in &self.games {
            if g.name.chars().count() > 256 || g.name.chars().any(hides) || g.tags.len() > 32 {
                return bad("a name or tag list too long");
            }
            if g.deck > 3 || g.review_pct.is_some_and(|p| p > 100) || g.cover.as_deref().is_some_and(|c| !is_steam_cover(c)) {
                return bad("a rating, score or cover out of range");
            }
        }
        if self
            .tag_names
            .iter()
            .any(|(k, v)| k.parse::<u32>().map_or(true, |n| n.to_string() != *k) || v.chars().count() > 64 || v.chars().any(hides))
        {
            return bad("a tag name");
        }
        Ok(())
    }
}

/// `steam.home.suggest` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HomeSuggestParams {
    /// A game of the user's library.
    pub appid: AppId,
    /// The line under it: 1 to 80 characters, one line.
    pub text: String,
}

impl Validate for HomeSuggestParams {
    fn validate(&self) -> Result<(), RpcError> {
        let n = self.text.chars().count();
        if n == 0 || n > 80 || self.text.chars().any(hides) || self.text.trim().is_empty() {
            return Err(RpcError::invalid("`text`: 1 to 80 characters on one line, not only spaces"));
        }
        Ok(())
    }
}

/// `{appid}` params (`steam.apps.details`, `steam.apps.launch`, `steam.apps.launchOptions.get`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppIdParams {
    /// App id.
    pub appid: AppId,
}

impl Validate for AppIdParams {}

/// The effective compatibility tool of an app.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompatTool {
    /// Internal tool name (`proton_9`, `GE-Proton10-4`).
    pub name: String,
    /// From the per-app mapping (true) or the default mapping `"0"` (false).
    pub per_game: bool,
}

/// A non-Steam shortcut's fields (only with `steam.shortcuts.read`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortcutInfo {
    /// Program.
    pub exe: String,
    /// Start folder.
    pub start_dir: String,
    /// Launch options.
    pub launch_options: String,
}

/// `steam.apps.details` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AppDetails {
    /// App id.
    pub appid: AppId,
    /// Name.
    pub name: String,
    /// Installed on this device.
    pub installed: bool,
    /// A non-Steam shortcut.
    pub is_shortcut: bool,
    /// Install directory name (not a path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub install_dir: Option<String>,
    /// Bytes on disk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_on_disk: Option<u64>,
    /// Steam build id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_id: Option<u64>,
    /// Last update, Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_updated: Option<u64>,
    /// The effective compatibility tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compat_tool: Option<CompatTool>,
    /// Shortcut fields (shortcuts only, with `steam.shortcuts.read`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<ShortcutInfo>,
}

/// `steam.apps.current` result (or `null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentApp {
    /// App id.
    pub appid: AppId,
    /// Name.
    pub name: String,
}

/// `managed` of `steam.apps.launchOptions.get`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedOptions {
    /// Declared variables present (`{NAME: value}`, the last copy).
    pub vars: BTreeMap<String, String>,
    /// Declared arguments present.
    pub args: Vec<String>,
}

/// `steam.apps.launchOptions.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchOptionsInfo {
    /// The whole launch-options string.
    pub text: String,
    /// What the plugin manages.
    pub managed: ManagedOptions,
    /// Parser warnings.
    pub warnings: Vec<LaunchWarning>,
}

/// `args` of `steam.apps.launchOptions.set`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArgsChange {
    /// Declared args to append (before the tail) when not yet present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub add: Option<Vec<String>>,
    /// Declared args to remove.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remove: Option<Vec<String>>,
}

/// `steam.apps.launchOptions.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchOptionsSetParams {
    /// App id.
    pub appid: AppId,
    /// Variable → new value, or `null` to remove it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vars: Option<BTreeMap<String, Option<String>>>,
    /// Arguments to add or remove.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<ArgsChange>,
}

impl Validate for LaunchOptionsSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        for name in self.vars.iter().flat_map(|v| v.keys()) {
            if !crate::manifest::is_env_name(name) {
                return Err(RpcError::invalid(format!("`{name}` is not a variable name")));
            }
        }
        Ok(())
    }
}

/// `steam.apps.launchOptions.set` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchOptionsText {
    /// The launch options as read back.
    pub text: String,
}

/// `root` of `steam.gamefiles.*`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GamefilesRoot {
    /// `steamapps/common/<installDir>`.
    Install,
    /// `steamapps/compatdata/<appid>/pfx`.
    Prefix,
}

/// Is `p` a valid `steam.gamefiles.*` path (§5.3): relative, `/`-separated, segments of any
/// UTF-8 except `/`, NUL and control characters, no empty, `.` or `..` segments, ≤ 1,024 bytes?
pub fn is_gamefiles_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= limits::GAMEFILES_PATH_MAX_BYTES
        && p.split('/').all(|s| !s.is_empty() && s != "." && s != ".." && !rules::has_control(s))
}

/// Is `p` refused under `root: "prefix"` (§5.3): at or below `drive_c/users/`, or one of the
/// registry files at the prefix root (ASCII case-insensitive)?
pub fn gamefiles_prefix_denied(p: &str) -> bool {
    let l = p.to_ascii_lowercase();
    l == "drive_c/users" || l.starts_with("drive_c/users/") || ["user.reg", "userdef.reg", "system.reg"].contains(&l.as_str())
}

/// Does `glob` (`*` and `?` only, ASCII case-insensitive) match the base name `name`?
pub fn glob_matches(glob: &str, name: &str) -> bool {
    let g: Vec<char> = glob.chars().map(|c| c.to_ascii_lowercase()).collect();
    let n: Vec<char> = name.chars().map(|c| c.to_ascii_lowercase()).collect();
    let (mut gi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if gi < g.len() && (g[gi] == '?' || g[gi] == n[ni]) {
            gi += 1;
            ni += 1;
        } else if gi < g.len() && g[gi] == '*' {
            star = Some(gi);
            mark = ni;
            gi += 1;
        } else if let Some(s) = star {
            gi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    while gi < g.len() && g[gi] == '*' {
        gi += 1;
    }
    gi == g.len()
}

/// `steam.gamefiles.find` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GamefilesFindParams {
    /// App id.
    pub appid: AppId,
    /// Root.
    pub root: GamefilesRoot,
    /// 1–16 globs of 1–64 bytes (`*` and `?`), matched against base names.
    pub names: Vec<String>,
    /// Levels below the root, 1–10 (default 10).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u32>,
    /// Directory entries visited, 1–20,000 (default 20,000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

impl Validate for GamefilesFindParams {
    fn validate(&self) -> Result<(), RpcError> {
        if self.names.is_empty() || self.names.len() > 16 {
            return Err(RpcError::invalid("`names` must have 1 to 16 globs"));
        }
        for g in &self.names {
            if g.is_empty() || g.len() > 64 || g.contains(['/', '[', ']', '\\', '\0']) || rules::has_control(g) {
                return Err(RpcError::invalid(format!("`{g}` is not a glob of 1 to 64 bytes with `*` and `?` only")));
            }
        }
        in_range("depth", self.depth, 1, limits::GAMEFILES_MAX_DEPTH)?;
        in_range("max", self.max, 1, limits::GAMEFILES_MAX_ENTRIES)
    }
}

/// One `steam.gamefiles.find` hit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoundFile {
    /// Path relative to the root.
    pub path: String,
    /// Size in bytes.
    pub size: u64,
}

/// `steam.gamefiles.find` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FoundFiles {
    /// Hits sorted by path.
    pub files: Vec<FoundFile>,
    /// `max` or the 5 s limit stopped the walk.
    pub truncated: bool,
}

/// `{appid, root, path}` params (`steam.gamefiles.stat`, `steam.gamefiles.fileVersion`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GamefilesPathParams {
    /// App id.
    pub appid: AppId,
    /// Root.
    pub root: GamefilesRoot,
    /// Path below the root.
    pub path: String,
}

impl Validate for GamefilesPathParams {
    fn validate(&self) -> Result<(), RpcError> {
        if !is_gamefiles_path(&self.path) {
            return Err(RpcError::invalid("`path` must be relative, without `.`/`..`, NUL or control characters, ≤ 1024 bytes"));
        }
        Ok(())
    }
}

/// `steam.gamefiles.read` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GamefilesReadParams {
    /// App id.
    pub appid: AppId,
    /// Root.
    pub root: GamefilesRoot,
    /// Path below the root.
    pub path: String,
    /// First byte (default 0; ignored with `fromEnd`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<u64>,
    /// 1–262,144 (default 262,144).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_bytes: Option<u64>,
    /// Read the last min(size, maxBytes) bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_end: Option<bool>,
    /// Result encoding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoding: Option<Encoding>,
}

impl Validate for GamefilesReadParams {
    fn validate(&self) -> Result<(), RpcError> {
        if !is_gamefiles_path(&self.path) {
            return Err(RpcError::invalid("`path` must be relative, without `.`/`..`, NUL or control characters, ≤ 1024 bytes"));
        }
        in_range("maxBytes", self.max_bytes, 1, limits::GAMEFILES_READ_MAX_BYTES)
    }
}

/// `steam.gamefiles.read` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GamefilesData {
    /// The bytes in `encoding`.
    pub data: String,
    /// Encoding of `data`.
    pub encoding: Encoding,
    /// The actual start.
    pub offset: u64,
    /// The file size.
    pub size: u64,
}

/// `steam.gamefiles.fileVersion` result (or `null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileVersion {
    /// `VS_FIXEDFILEINFO` file version, `a.b.c.d`.
    pub file_version: String,
    /// Product version, `a.b.c.d`.
    pub product_version: String,
}

/// `steam.texts.get` params: Steam's text keys, as its UI names them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamTextsParams {
    /// 1–64 keys of 1–128 ASCII letters, digits, `_`, `-` and `.`.
    pub keys: Vec<String>,
}

impl Validate for SteamTextsParams {
    fn validate(&self) -> Result<(), RpcError> {
        let ok = |k: &String| (1..=128).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b));
        if !(1..=64).contains(&self.keys.len()) || !self.keys.iter().all(ok) {
            return Err(RpcError::invalid("`keys`: 1 to 64 keys of 1 to 128 ASCII letters, digits, `_`, `-` and `.`"));
        }
        Ok(())
    }
}

/// `steam.texts.get` result: the keys Steam has a text for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamTexts {
    /// Key → text, in Steam's language, else English.
    pub texts: BTreeMap<String, String>,
}

/// `steam.user.current` result (or `null`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamUser {
    /// SteamID64 as a decimal string (exceeds JS safe integers).
    pub steamid: String,
    /// Persona name.
    pub persona: String,
}

/// Artwork kinds `steam.artwork.*` may change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtworkKind {
    /// Portrait grid capsule.
    Grid,
    /// Hero banner.
    Hero,
    /// Logo.
    Logo,
    /// Icon.
    Icon,
    /// Wide grid capsule.
    Wide,
}

/// Where `steam.artwork.set` takes its image from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtworkSource<'a> {
    /// `asset:<package path>`.
    Asset(&'a str),
    /// A path under the plugin's `files/` (needs `files.plugin`).
    Files(&'a str),
}

/// `steam.artwork.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtworkSetParams {
    /// App id.
    pub appid: AppId,
    /// Kind.
    pub kind: ArtworkKind,
    /// `asset:<package path>` or a path under `files/`.
    pub path: String,
}

impl ArtworkSetParams {
    /// The parsed source (valid after [`Validate::validate`]).
    pub fn source(&self) -> ArtworkSource<'_> {
        match self.path.strip_prefix("asset:") {
            Some(p) => ArtworkSource::Asset(p),
            None => ArtworkSource::Files(&self.path),
        }
    }
}

impl Validate for ArtworkSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        let p = self.path.strip_prefix("asset:").unwrap_or(&self.path);
        check_path("path", p)?;
        let ext = p.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        if !matches!(ext.as_deref(), Some("png" | "jpg" | "jpeg")) {
            return Err(RpcError::invalid("`path` must be a png or jpg file"));
        }
        Ok(())
    }
}

/// What `steam.storage.*` reads or clears: a folder of Steam's library, one subfolder per app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StorageKind {
    /// `steamapps/shadercache`: compiled shaders, which Steam builds again.
    ShaderCache,
    /// `steamapps/compatdata`: Proton prefixes, where games may keep saves and settings.
    CompatData,
}

impl StorageKind {
    /// The folder under `steamapps`.
    pub fn dir(self) -> &'static str {
        match self {
            StorageKind::ShaderCache => "shadercache",
            StorageKind::CompatData => "compatdata",
        }
    }
}

/// `steam.storage.usage` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageUsageParams {
    /// Kind.
    pub kind: StorageKind,
}

impl Validate for StorageUsageParams {}

/// One app's use of a [`StorageKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppStorage {
    /// App id.
    pub appid: AppId,
    /// Bytes of its files.
    pub bytes: u64,
}

/// `steam.storage.usage` result: the apps with a folder, most bytes first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageUsage {
    /// Apps.
    pub apps: Vec<AppStorage>,
}

/// `steam.storage.clear` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageClearParams {
    /// Kind.
    pub kind: StorageKind,
    /// 1–256 different apps.
    pub appids: Vec<AppId>,
}

impl Validate for StorageClearParams {
    fn validate(&self) -> Result<(), RpcError> {
        let unique = self.appids.iter().collect::<HashSet<_>>().len() == self.appids.len();
        if !(1..=256).contains(&self.appids.len()) || !unique {
            return Err(RpcError::invalid("`appids`: 1 to 256 different apps"));
        }
        Ok(())
    }
}

/// `steam.storage.clear` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorageCleared {
    /// The apps whose folder was removed.
    pub appids: Vec<AppId>,
    /// Bytes freed.
    pub bytes: u64,
}

/// Steam's animations `steam.movies.*` change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SteamMovie {
    /// Shown while Steam starts.
    Boot,
    /// Shown when the device goes to sleep.
    Suspend,
    /// Shown when it goes to sleep from the loading animation.
    Throbber,
}

impl SteamMovie {
    /// Its file in Steam's `config/uioverrides/movies`.
    pub fn file(self) -> &'static str {
        match self {
            SteamMovie::Boot => "deck_startup.webm",
            SteamMovie::Suspend => "steam_os_suspend.webm",
            SteamMovie::Throbber => "steam_os_suspend_from_throbber.webm",
        }
    }
}

/// `steam.movies.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MovieSetParams {
    /// Movie.
    pub movie: SteamMovie,
    /// `asset:<package path>`, a path under `files/`, or under the Decky backend's `decky/runtime/`.
    pub path: String,
}

/// Where `steam.movies.set` takes its video from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovieSource<'a> {
    /// `asset:<package path>`.
    Asset(&'a str),
    /// A path under the plugin's `files/` (needs `files.plugin`).
    Files(&'a str),
    /// A path under the Decky backend's `runtime` dir (`decky/runtime/…`).
    DeckyRuntime(&'a str),
}

impl MovieSetParams {
    /// The parsed source (valid after [`Validate::validate`]).
    pub fn source(&self) -> MovieSource<'_> {
        if let Some(p) = self.path.strip_prefix("asset:") {
            MovieSource::Asset(p)
        } else if let Some(p) = self.path.strip_prefix("decky/runtime/") {
            MovieSource::DeckyRuntime(p)
        } else {
            MovieSource::Files(&self.path)
        }
    }
}

impl Validate for MovieSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        let p = match self.source() {
            MovieSource::Asset(p) | MovieSource::Files(p) | MovieSource::DeckyRuntime(p) => p,
        };
        check_path("path", p)?;
        if !p.to_ascii_lowercase().ends_with(".webm") {
            return Err(RpcError::invalid("`path` must be a webm file"));
        }
        Ok(())
    }
}

/// `steam.movies.reset` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MovieResetParams {
    /// Movie.
    pub movie: SteamMovie,
}

impl Validate for MovieResetParams {}

/// A paired Bluetooth device (`system.bluetooth.get`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothDevice {
    /// `AA:BB:CC:DD:EE:FF`, upper case.
    pub address: String,
    /// The name BlueZ shows (its alias).
    pub name: String,
    /// BlueZ's freedesktop icon name (`input-gaming`, `audio-headset`, ...), `""` when it has none.
    pub icon: String,
    /// Connected now.
    pub connected: bool,
    /// Battery percent, when the device reports one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery: Option<u8>,
}

/// `system.bluetooth.get` result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothState {
    /// BlueZ runs and has an adapter.
    pub available: bool,
    /// The adapter is on.
    pub powered: bool,
    /// The paired devices.
    pub devices: Vec<BluetoothDevice>,
}

/// `system.bluetooth.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothSetParams {
    /// Turn the adapter on or off.
    pub powered: bool,
}

impl Validate for BluetoothSetParams {}

/// `system.bluetooth.connect` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BluetoothConnectParams {
    /// A paired device's address, `AA:BB:CC:DD:EE:FF` (either case).
    pub address: String,
    /// Connect, or disconnect.
    pub connected: bool,
}

/// Is `a` a Bluetooth address, `AA:BB:CC:DD:EE:FF` in either case?
pub fn is_bluetooth_address(a: &str) -> bool {
    a.len() == 17 && a.split(':').all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

impl Validate for BluetoothConnectParams {
    fn validate(&self) -> Result<(), RpcError> {
        if !is_bluetooth_address(&self.address) {
            return Err(RpcError::invalid("`address`: a Bluetooth address, AA:BB:CC:DD:EE:FF"));
        }
        Ok(())
    }
}

/// `steam.artwork.reset` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtworkResetParams {
    /// App id.
    pub appid: AppId,
    /// Kind.
    pub kind: ArtworkKind,
}

impl Validate for ArtworkResetParams {}

/// `system.info` OS part.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OsInfo {
    /// `ID` from os-release.
    pub id: String,
    /// `NAME`.
    pub name: String,
    /// `VERSION_ID`, else `BUILD_ID`, else `""`.
    pub version: String,
}

/// Battery state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BatteryInfo {
    /// Charge, 0–100.
    pub percent: u8,
    /// Status Charging.
    pub charging: bool,
    /// External power online.
    pub ac: bool,
}

/// `system.info` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemInfo {
    /// DMI vendor (`""` when unreadable).
    pub vendor: String,
    /// DMI product.
    pub product: String,
    /// DMI board.
    pub board: String,
    /// OS.
    pub os: OsInfo,
    /// Kernel release.
    pub kernel: String,
    /// First 32 hex of HMAC-SHA256(boot UUID, plugin id) ([`boot_id_for`]).
    pub boot_id: String,
    /// Battery, `null` when there is none.
    pub battery: Option<BatteryInfo>,
    /// os-release ID is `steamos`.
    pub steamos: bool,
}

/// The per-plugin boot id of `system.info` (§5.3): the first 32 hex characters of
/// HMAC-SHA256(key = the boot UUID as read from the kernel, message = the plugin id).
pub fn boot_id_for(boot_uuid: &str, plugin: &PluginId) -> String {
    use sha2::{Digest, Sha256};
    const BLOCK: usize = 64;
    let mut key = boot_uuid.trim().as_bytes().to_vec();
    if key.len() > BLOCK {
        key = Sha256::digest(&key).to_vec();
    }
    key.resize(BLOCK, 0);
    let ipad: Vec<u8> = key.iter().map(|b| b ^ 0x36).collect();
    let opad: Vec<u8> = key.iter().map(|b| b ^ 0x5c).collect();
    let inner = Sha256::new().chain_update(&ipad).chain_update(plugin.as_str().as_bytes()).finalize();
    let mac = Sha256::new().chain_update(&opad).chain_update(inner).finalize();
    hex::encode(mac)[..32].to_owned()
}

/// `system.sensors.read` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SensorsParams {
    /// Also read GPU clocks (only while a surface of the plugin is open).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_clocks: Option<bool>,
}

impl Validate for SensorsParams {}

/// `gpu` of `system.sensors.read`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GpuSensors {
    /// Busy percent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy_pct: Option<f64>,
    /// Current clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cur_mhz: Option<u32>,
    /// Actual clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub act_mhz: Option<u32>,
    /// Throttle reasons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasons: Option<Vec<String>>,
}

/// `throttle` of `system.sensors.read`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThrottleSensors {
    /// Cumulative CPU package throttle time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
}

/// `battery` of `system.sensors.read`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BatterySensors {
    /// Draw in W, positive while discharging.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draw_w: Option<f64>,
    /// Minutes left while discharging.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_left_min: Option<f64>,
    /// Minutes to full while charging.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_to_full_min: Option<f64>,
}

/// `system.sensors.read` result. A field the device does not expose is left out.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sensors {
    /// CPU package temperature.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_temp_c: Option<f64>,
    /// GPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu: Option<GpuSensors>,
    /// Throttling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub throttle: Option<ThrottleSensors>,
    /// Fan speed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_rpm: Option<u32>,
    /// Battery.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery: Option<BatterySensors>,
    /// CPU package power in W from the Hw1 provider (`system.power.advanced` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_w: Option<f64>,
}

/// `system.tdp.get` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tdp {
    /// Current limit.
    pub watts: u32,
    /// Lowest allowed.
    pub min: u32,
    /// Highest allowed.
    pub max: u32,
    /// What applies now, when a provider holds a value above its battery maximum (§11.4).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effective: Option<u32>,
    /// `battery` while capped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capped: Option<Capped>,
}

/// `system.tdp.set` params (`EINVAL` outside `[min, max]`; never clamped).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TdpSetParams {
    /// New limit.
    pub watts: u32,
}

impl Validate for TdpSetParams {}

/// `system.gpu.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GpuState {
    /// Performance level (steamos-manager names, e.g. `auto`, `manual`).
    pub level: String,
    /// Available levels.
    pub levels: Vec<String>,
    /// Manual clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_mhz: Option<u32>,
    /// Lowest manual clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<u32>,
    /// Highest manual clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u32>,
}

/// `system.gpu.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GpuSetParams {
    /// Level.
    pub level: String,
    /// Clock for the manual level.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock_mhz: Option<u32>,
}

impl Validate for GpuSetParams {}

/// `system.profile.get` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Current profile.
    pub profile: String,
    /// Available profiles.
    pub available: Vec<String>,
}

/// `system.profile.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileSetParams {
    /// Profile name.
    pub profile: String,
}

impl Validate for ProfileSetParams {}

/// `system.cpuBoost.get` result and `system.cpuBoost.set` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CpuBoost {
    /// CPU boost on.
    pub enabled: bool,
}

impl Validate for CpuBoost {}

/// The v1.1 ids of the power-conflict table (§5.3; `som-remote:<bus name>` for TdpLimit1
/// remotes comes on top).
pub const POWER_CONFLICT_IDS: &[&str] = &[
    "thermald",
    "power-profiles-daemon",
    "tuned",
    "tuned-ppd",
    "intel_lpmd",
    "powerstation",
    "oxp3-tdp-sync",
    "onex3-tdp",
    "hhd",
    "decky-simpledeckytdp",
    "decky-powercontrol",
    "decky-powertools",
];

/// What a conflicting power manager does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictKind {
    /// Would fight power limits.
    Blocks,
    /// Changes CPU energy policy.
    Cpu,
}

/// One `system.power.conflicts` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowerConflict {
    /// Table id ([`POWER_CONFLICT_IDS`]) or `som-remote:<bus name>`.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Kind.
    pub kind: ConflictKind,
    /// The systemd unit, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unit: Option<String>,
    /// Runs now.
    pub active: bool,
    /// Plain-words guidance (≤ 300 chars).
    pub how: String,
}

/// `system.chargeLimit.get` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChargeLimit {
    /// Current limit.
    pub percent: u8,
    /// Lowest allowed.
    pub min: u8,
    /// Highest allowed.
    pub max: u8,
}

/// `system.chargeLimit.set` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChargeLimitSetParams {
    /// New limit.
    pub percent: u8,
}

impl Validate for ChargeLimitSetParams {
    fn validate(&self) -> Result<(), RpcError> {
        in_range("percent", Some(self.percent), 0, 100)
    }
}

/// `display.look.set` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookSetParams {
    /// One of the plugin's own `looks` ids.
    pub id: String,
}

impl Validate for LookSetParams {}

/// `source` of `session.env.read`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EnvSource {
    /// The systemd user manager's environment.
    Session,
    /// The running Steam client's environment.
    Steam,
}

/// `session.env.read` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvReadParams {
    /// Which environment.
    pub source: EnvSource,
}

impl Validate for EnvReadParams {}

/// One `systemd.user.units` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitState {
    /// Unit name.
    pub unit: String,
    /// LoadState.
    pub load: String,
    /// ActiveState.
    pub active: String,
    /// UnitFileState (`""` when none).
    pub file: String,
}

/// `clipboard.write` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClipboardParams {
    /// Text (≤ 64 KiB).
    pub text: String,
}

impl Validate for ClipboardParams {
    fn validate(&self) -> Result<(), RpcError> {
        if self.text.len() > limits::CLIPBOARD_MAX_BYTES {
            return Err(RpcError::invalid("`text` is at most 64 KiB"));
        }
        Ok(())
    }
}

/// Is `s` a `Namespace.Method` name?
pub fn is_steam_method_name(s: &str) -> bool {
    let ident = |p: &str, first_upper_ok: bool| {
        let b = p.as_bytes();
        !b.is_empty()
            && b.len() <= 128
            && (b[0].is_ascii_alphabetic() || (!first_upper_ok && b[0] == b'_'))
            && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
    };
    s.split_once('.').is_some_and(|(ns, m)| ident(ns, true) && ident(m, false) && !m.contains('.'))
}

/// `steam.call` params (plugin-callable allowlist + arity check, §7.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamCallParams {
    /// `Namespace.Method` of `SteamClient`.
    pub method: String,
    /// Arguments (≤ 16, default `[]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Vec<Value>>,
}

impl Validate for SteamCallParams {
    fn validate(&self) -> Result<(), RpcError> {
        if !is_steam_method_name(&self.method) {
            return Err(RpcError::invalid("`method` must be `Namespace.Method`"));
        }
        if self.args.as_ref().is_some_and(|a| a.len() > limits::STEAM_CALL_MAX_ARGS) {
            return Err(RpcError::invalid("at most 16 args"));
        }
        Ok(())
    }
}

/// `steam.unregister` params (Phase D, §7.2): the handle a registration's `steam.call` returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamUnregisterParams {
    /// The registration's handle.
    #[serde(deserialize_with = "crate::strict::safe_int")]
    pub handle: u64,
}

impl Validate for SteamUnregisterParams {}

/// `steam.store.get` params (read-only, allowlisted members).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamStoreGetParams {
    /// Store name (one of the §7 stores with allowlist entries).
    pub store: String,
    /// Dotted member path inside the store.
    pub path: String,
}

impl Validate for SteamStoreGetParams {
    fn validate(&self) -> Result<(), RpcError> {
        crate::callable::check_store_path_syntax(&self.path).map_err(RpcError::invalid)?;
        if !crate::callable::is_js_ident(&self.store) {
            return Err(RpcError::invalid("`store` must be an identifier"));
        }
        Ok(())
    }
}

/// `ui.refresh` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiRefreshParams {
    /// Surface kind (not a modal).
    pub surface: SurfaceKind,
    /// Contribution id.
    pub id: String,
    /// Surface instance.
    #[serde(deserialize_with = "crate::strict::safe_int")]
    pub inst: u64,
}

impl Validate for UiRefreshParams {}

fn check_dialog_common(title: &str, body: &str, lines: Option<&Vec<String>>) -> Result<(), RpcError> {
    chars_between("title", title, 1, limits::DIALOG_TITLE_MAX_CHARS)?;
    if body.is_empty() || body.len() > limits::DIALOG_BODY_MAX_BYTES {
        return Err(RpcError::invalid("`body` must be 1 byte to 4 KiB"));
    }
    if let Some(lines) = lines {
        if lines.len() > limits::DIALOG_MAX_LINES {
            return Err(RpcError::invalid("at most 32 `lines`"));
        }
        for l in lines {
            chars_between("lines[]", l, 0, limits::DIALOG_LINE_MAX_CHARS)?;
        }
    }
    Ok(())
}

/// `ui.confirm` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmParams {
    /// Title, 1–80 chars.
    pub title: String,
    /// Body, 1 B–4 KiB.
    pub body: String,
    /// Up to 32 lines of ≤ 200 chars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
    /// OK label, 1–32 chars.
    pub ok: String,
    /// Cancel label, 1–32 chars (default: the host's "Cancel").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cancel: Option<String>,
    /// Draw OK as danger and focus Cancel first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive: Option<bool>,
}

impl Validate for ConfirmParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_dialog_common(&self.title, &self.body, self.lines.as_ref())?;
        chars_between("ok", &self.ok, 1, limits::DIALOG_BUTTON_MAX_CHARS)?;
        if let Some(c) = &self.cancel {
            chars_between("cancel", c, 1, limits::DIALOG_BUTTON_MAX_CHARS)?;
        }
        Ok(())
    }
}

/// `ui.details` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DetailsParams {
    /// Title, 1–80 chars.
    pub title: String,
    /// Body, 1 B–4 KiB.
    pub body: String,
    /// Up to 32 lines of ≤ 200 chars.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<Vec<String>>,
}

impl Validate for DetailsParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_dialog_common(&self.title, &self.body, self.lines.as_ref())
    }
}

/// Is `s` a modal id `m:<n>` (`n` decimal without leading zeros, ≤ 2^53 − 1)?
pub fn is_modal_id(s: &str) -> bool {
    s.strip_prefix("m:").is_some_and(|d| {
        !d.is_empty()
            && d.len() <= 16
            && d.bytes().all(|b| b.is_ascii_digit())
            && !(d.len() > 1 && d.starts_with('0'))
            && d.parse::<u64>().is_ok_and(|n| n <= crate::strict::MAX_SAFE_INTEGER)
    })
}

/// `ui.modal.open` params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModalOpenParams {
    /// The parent surface (not a modal).
    pub surface: SurfaceKind,
    /// Contribution id.
    pub id: String,
    /// The parent surface instance.
    #[serde(deserialize_with = "crate::strict::safe_int")]
    pub inst: u64,
    /// The modal's tree (§6, root `panel`; or §6.8, root `elements`, when the parent is an element-tree instance),
    /// checked by the host.
    pub tree: Value,
}

impl Validate for ModalOpenParams {}

/// `ui.modal.open` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ModalId {
    /// `m:<n>`.
    pub modal_id: String,
}

impl Validate for ModalId {
    fn validate(&self) -> Result<(), RpcError> {
        if !is_modal_id(&self.modal_id) {
            return Err(RpcError::invalid("`modalId` must be `m:<n>`"));
        }
        Ok(())
    }
}

/// `ui.openUrl` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenUrlParams {
    /// `https://` URL.
    pub url: String,
}

/// Check a `ui.openUrl` URL (§5.3): `https://`, ≤ 2,048 bytes, no userinfo, no port other than
/// 443, a valid public hostname.
pub fn check_open_url(url: &str) -> Result<rules::WebUrl<'_>, RpcError> {
    let u = rules::parse_web_url(url, rules::MAX_WEB_URL_BYTES).map_err(|e| RpcError::invalid(format!("`url`: {e}")))?;
    if u.port.is_some_and(|p| p != 443) {
        return Err(RpcError::invalid("`url`: no port other than 443"));
    }
    Ok(u)
}

/// Does the `openUrl` sheet have to be a confirm for this URL (§5.3) when the plugin and host were
/// not approved before: it has a query or fragment, or is longer than 200 bytes?
pub fn open_url_always_confirms(url: &str) -> bool {
    match rules::parse_web_url(url, rules::MAX_WEB_URL_BYTES) {
        Ok(u) => url.len() > 200 || u.has_query_or_fragment(),
        Err(_) => true,
    }
}

impl Validate for OpenUrlParams {
    fn validate(&self) -> Result<(), RpcError> {
        check_open_url(&self.url).map(|_| ())
    }
}

/// `ui.openUrl` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Opened {
    /// The user pressed the open button.
    pub opened: bool,
}

/// `ui.navigate` params (Phase D, §5.6): exactly one of a path (a declared route's or a reviewed Steam page's),
/// `back: true` (close the plugin's open route page) and `closeSideMenus: true` (close Steam's side menus).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct NavigateParams {
    /// The path the frontend navigates to.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub path: Option<String>,
    /// Close the plugin's open route page, as B does (`Navigation.NavigateBack`).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub back: Option<bool>,
    /// Close Steam's side menus (`Navigation.CloseSideMenus`).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub close_side_menus: Option<bool>,
}

impl Validate for NavigateParams {
    fn validate(&self) -> Result<(), RpcError> {
        match (&self.path, self.back, self.close_side_menus) {
            (Some(_), None, None) | (None, Some(true), None) | (None, None, Some(true)) => Ok(()),
            _ => Err(RpcError::invalid("exactly one of `path`, `back: true` and `closeSideMenus: true`")),
        }
    }
}

/// `ui.styles` params (Phase D, §6.9): the plugin's document stylesheets, at most
/// [`limits::STYLE_SHEETS_MAX`] of at most 256 KiB each (`EQUOTA`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StylesParams {
    /// Their text.
    pub sheets: Vec<String>,
}

impl Validate for StylesParams {
    fn validate(&self) -> Result<(), RpcError> {
        if self.sheets.len() > limits::STYLE_SHEETS_MAX || self.sheets.iter().any(|s| s.len() > crate::ui::css::MAX_SHEET_BYTES) {
            return Err(RpcError::new(ErrorCode::Equota, "at most 64 sheets of at most 256 KiB each"));
        }
        Ok(())
    }
}

/// `ui.ref` params (Phase D, §6.8 rule 11): an action on node `key` of an `elements` instance's tree, or of its
/// modal's (`surface: "modal"`, no `inst`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefParams {
    /// Surface (`modal` with the modal id).
    pub surface: Surface,
    /// Contribution id or modal id.
    pub id: String,
    /// Surface instance (`None` exactly for modals).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::opt_safe_int")]
    pub inst: Option<u64>,
    /// The node's `key`.
    pub key: String,
    /// The action.
    pub op: RefOp,
    /// `{block?, inline?, behavior?}` for `scrollIntoView`, `{left?, top?, behavior?}` for `scrollTo` and `scrollBy`.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub args: Option<RefArgs>,
}

/// `ui.ref`'s `op`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(missing_docs)]
pub enum RefOp {
    Focus,
    Blur,
    ScrollIntoView,
    ScrollTo,
    ScrollBy,
    Play,
    Pause,
    ShowPopover,
    HidePopover,
    RequestFullscreen,
    ExitFullscreen,
}

/// `ui.ref`'s `args`, as the DOM methods take them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(missing_docs)]
pub struct RefArgs {
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub block: Option<ScrollAlign>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub inline: Option<ScrollAlign>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub behavior: Option<ScrollBehavior>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub left: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub top: Option<f64>,
}

/// `block` and `inline` of `scrollIntoView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(missing_docs)]
pub enum ScrollAlign {
    Start,
    Center,
    End,
    Nearest,
}

/// `behavior` of the scroll methods.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(missing_docs)]
pub enum ScrollBehavior {
    Auto,
    Instant,
    Smooth,
}

impl Validate for RefParams {
    fn validate(&self) -> Result<(), RpcError> {
        super::check_inst(self.surface, self.inst).map_err(RpcError::invalid)?;
        if self.key.is_empty() || self.key.len() > crate::ui::elements::MAX_KEY_BYTES {
            return Err(RpcError::invalid("`key` must be 1 to 64 bytes"));
        }
        let fits = match (self.op, &self.args) {
            (_, None) => true,
            (RefOp::ScrollIntoView, Some(a)) => a.left.is_none() && a.top.is_none(),
            (RefOp::ScrollTo | RefOp::ScrollBy, Some(a)) => a.block.is_none() && a.inline.is_none(),
            _ => false,
        };
        if !fits {
            return Err(RpcError::invalid("these `args` do not fit this `op`"));
        }
        Ok(())
    }
}

/// `backend.call` params (Phase D, §5.5), also the backend's `decky.call` invoke:
/// `{method, args?}` (`callable`) or `{method, kwargs}` (`callPluginMethod`), within the inline
/// payload rule.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackendCallParams {
    /// The backend's method.
    pub method: String,
    /// Positional arguments.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub args: Option<Vec<Value>>,
    /// Keyword arguments.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::strict::some")]
    pub kwargs: Option<Map<String, Value>>,
}

impl Validate for BackendCallParams {
    fn validate(&self) -> Result<(), RpcError> {
        if self.args.is_some() && self.kwargs.is_some() {
            return Err(RpcError::invalid("`args` and `kwargs` exclude each other"));
        }
        if serde_json::to_vec(self).map_or(usize::MAX, |b| b.len()) > MAX_INLINE_PAYLOAD_BYTES {
            return Err(RpcError::new(ErrorCode::Equota, "the params are over the 768 KiB inline limit"));
        }
        Ok(())
    }
}

/// `actions.run` params (Phase D, §12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRunParams {
    /// A declared action's id.
    pub id: String,
}

impl Validate for ActionRunParams {
    fn validate(&self) -> Result<(), RpcError> {
        if !rules::is_contribution_id(&self.id) {
            return Err(RpcError::invalid("`id` must be an action id (^[a-z0-9][a-z0-9-]{0,47}$)"));
        }
        Ok(())
    }
}

/// `actions.run` result: the action's exit code and output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionRunResult {
    /// Exit code.
    pub code: i32,
    /// stdout, at most 64 KiB.
    pub stdout: String,
    /// stderr, at most 64 KiB.
    pub stderr: String,
    /// stdout or stderr was cut.
    pub truncated: bool,
}

impl Validate for ActionRunResult {
    fn validate(&self) -> Result<(), RpcError> {
        if self.stdout.len().max(self.stderr.len()) > limits::ACTION_OUTPUT_MAX_BYTES {
            return Err(RpcError::invalid("`stdout` and `stderr` are at most 64 KiB each"));
        }
        Ok(())
    }
}

macro_rules! methods {
    ($( $(#[$doc:meta])* $marker:ident = $name:literal : $params:ty => $result:ty ;)*) => {
        $(
            $(#[$doc])*
            #[derive(Debug, Clone, Copy, PartialEq, Eq)]
            pub struct $marker;
            impl BrokerMethod for $marker {
                const NAME: &'static str = $name;
                type Params = $params;
                type Result = $result;
            }
        )*
        /// Names of all methods with a marker type, in §5.3 order.
        pub const METHOD_NAMES: &[&str] = &[$($name),*];

        /// Decode `p` as the params of broker method `name` ([`parse_params`]) and re-encode them
        /// in canonical form (absent optionals dropped). Unknown methods and invalid params are
        /// `EINVAL` (or `EQUOTA` for oversized payloads). Lets a broker reject malformed calls
        /// before dispatching on the name.
        pub fn normalize_params(name: &str, p: &Value) -> Result<Value, RpcError> {
            match name {
                $($name => parse_params::<$marker>(p).and_then(|x| {
                    serde_json::to_value(x).map_err(|e| RpcError::new(ErrorCode::Einternal, e.to_string()))
                }),)*
                other => Err(RpcError::new(ErrorCode::Einval, format!("unknown method `{other}`"))),
            }
        }

        /// Decode `v` as the result of broker method `name` and re-encode it in canonical form.
        /// Unknown methods are `EINVAL`; a result that does not match the method's type, holds
        /// a `null` the shape does not allow, or breaks a rule of its type's [`Validate`] (a
        /// `system.fan.get` `mode` or `modes` entry that is not a fan mode) is `EINTERNAL` (a host
        /// bug). Lets fake hosts and tests check results against the types.
        pub fn normalize_result(name: &str, v: &Value) -> Result<Value, RpcError> {
            let bad = |e: String| RpcError::new(ErrorCode::Einternal, format!("invalid result for `{name}`: {e}"));
            match name {
                $($name => {
                    crate::strict::check_nulls(v, result_null_rules(name)).map_err(bad)?;
                    let r = serde_json::from_value::<<$marker as BrokerMethod>::Result>(v.clone()).map_err(|e| bad(e.to_string()))?;
                    {
                        #[allow(unused_imports)]
                        use result_check::{NoResultCheck as _, ValidateResult as _};
                        (&result_check::ResultCheck(&r)).check()
                    }
                    .map_err(|e| bad(e.message))?;
                    result_value::<$marker>(&r)
                })*
                other => Err(RpcError::new(ErrorCode::Einval, format!("unknown method `{other}`"))),
            }
        }
    };
}

/// Runs a result type's [`Validate`] when it has one (Rust's method lookup picks the by-value
/// `ValidateResult` impl before the by-reference `NoResultCheck` one), so [`normalize_result`]
/// checks every result type that has rules beyond its shape without a list to keep in step.
mod result_check {
    use super::{RpcError, Validate};

    pub struct ResultCheck<'a, T>(pub &'a T);

    pub trait ValidateResult {
        fn check(&self) -> Result<(), RpcError>;
    }

    impl<T: Validate> ValidateResult for ResultCheck<'_, T> {
        fn check(&self) -> Result<(), RpcError> {
            self.0.validate()
        }
    }

    pub trait NoResultCheck {
        fn check(&self) -> Result<(), RpcError>;
    }

    impl<T> NoResultCheck for &ResultCheck<'_, T> {
        fn check(&self) -> Result<(), RpcError> {
            Ok(())
        }
    }
}

/// Marker types, one per broker method (`methods::StorageGet` …), implementing [`BrokerMethod`].
pub mod methods {
    use super::*;

    methods! {
    /// `plugin.info {} -> {id, version, dataDir, layers}`
    PluginInfo = "plugin.info": Empty => super::PluginInfo;
    /// `plugin.asset.read {path, encoding?} -> string`
    PluginAssetRead = "plugin.asset.read": AssetReadParams => String;
    /// `settings.get {} -> {<key>: value}`
    SettingsGet = "settings.get": Empty => Map<String, Value>;
    /// `events.subscribe {names} -> {}`
    EventsSubscribe = "events.subscribe": SubscribeParams => Empty;
    /// `storage.get {key} -> value|null`
    StorageGet = "storage.get": KeyParams => Value;
    /// `storage.set {key, value}`
    StorageSet = "storage.set": StorageSetParams => Empty;
    /// `storage.delete {key}`
    StorageDelete = "storage.delete": KeyParams => Empty;
    /// `storage.keys {} -> [string]` (sorted by code point)
    StorageKeys = "storage.keys": Empty => Vec<String>;
    /// `secrets.get {key} -> string|null`
    SecretsGet = "secrets.get": KeyParams => Option<String>;
    /// `secrets.set {key, value}`
    SecretsSet = "secrets.set": SecretSetParams => Empty;
    /// `secrets.delete {key}`
    SecretsDelete = "secrets.delete": KeyParams => Empty;
    /// `fs.read {path, encoding?, offset?, length?} -> string`
    FsRead = "fs.read": FsReadParams => String;
    /// `fs.write {path, data, encoding?, append?}`
    FsWrite = "fs.write": FsWriteParams => Empty;
    /// `fs.list {path?} -> [{name, dir, size}]`
    FsList = "fs.list": FsListParams => Vec<FsEntry>;
    /// `fs.delete {path}`
    FsDelete = "fs.delete": FsPathParams => Empty;
    /// `fs.stat {path} -> {dir, size, modifiedMs}`
    FsStat = "fs.stat": FsPathParams => super::FsStat;
    /// `fs.home.read {path, maxBytes?, encoding?} -> string`
    FsHomeRead = "fs.home.read": HomeReadParams => String;
    /// `fs.home.stat {path} -> {dir, size, modifiedMs}`
    FsHomeStat = "fs.home.stat": HomePathParams => super::FsStat;
    /// `fs.system.read {path, maxBytes?, encoding?} -> string` (Phase H)
    FsSystemRead = "fs.system.read": SystemReadParams => String;
    /// `fs.system.stat {path} -> {dir, size, modifiedMs}` (Phase H)
    FsSystemStat = "fs.system.stat": SystemPathParams => super::FsStat;
    /// `toasts.show {title, body?, durationMs?}`
    ToastsShow = "toasts.show": ToastParams => Empty;
    /// `net.fetch {url, …} -> {status, headers, body, bodyEncoding, saved?}`
    NetFetch = "net.fetch": FetchParams => FetchResponse;
    /// `steam.apps.list {installedOnly?} -> [..]`
    SteamAppsList = "steam.apps.list": AppsListParams => Vec<AppSummary>;
    /// `steam.apps.library {after?} -> {games, tagNames, next?}`
    SteamAppsLibrary = "steam.apps.library": LibraryParams => LibraryPage;
    /// `steam.apps.details {appid} -> {..}`
    SteamAppsDetails = "steam.apps.details": AppIdParams => AppDetails;
    /// `steam.apps.current {} -> {appid, name}|null`
    SteamAppsCurrent = "steam.apps.current": Empty => Option<CurrentApp>;
    /// `steam.apps.launch {appid} -> {}`
    SteamAppsLaunch = "steam.apps.launch": AppIdParams => Empty;
    /// `steam.apps.launchOptions.get {appid} -> {text, managed, warnings}`
    SteamAppsLaunchOptionsGet = "steam.apps.launchOptions.get": AppIdParams => LaunchOptionsInfo;
    /// `steam.apps.launchOptions.set {appid, vars?, args?} -> {text}`
    SteamAppsLaunchOptionsSet = "steam.apps.launchOptions.set": LaunchOptionsSetParams => LaunchOptionsText;
    /// `steam.gamefiles.find {appid, root, names, depth?, max?} -> {files, truncated}`
    SteamGamefilesFind = "steam.gamefiles.find": GamefilesFindParams => FoundFiles;
    /// `steam.gamefiles.stat {appid, root, path} -> {dir, size, modifiedMs}`
    SteamGamefilesStat = "steam.gamefiles.stat": GamefilesPathParams => super::FsStat;
    /// `steam.gamefiles.read {appid, root, path, …} -> {data, encoding, offset, size}`
    SteamGamefilesRead = "steam.gamefiles.read": GamefilesReadParams => GamefilesData;
    /// `steam.gamefiles.fileVersion {appid, root, path} -> {fileVersion, productVersion}|null`
    SteamGamefilesFileVersion = "steam.gamefiles.fileVersion": GamefilesPathParams => Option<FileVersion>;
    /// `steam.user.current {} -> {steamid, persona}|null`
    SteamUserCurrent = "steam.user.current": Empty => Option<SteamUser>;
    /// `steam.texts.get {keys} -> {texts}`
    SteamTextsGet = "steam.texts.get": SteamTextsParams => SteamTexts;
    /// `steam.artwork.set {appid, kind, path}`
    SteamArtworkSet = "steam.artwork.set": ArtworkSetParams => Empty;
    /// `steam.artwork.reset {appid, kind}`
    SteamArtworkReset = "steam.artwork.reset": ArtworkResetParams => Empty;
    /// `steam.storage.usage {kind} -> {apps}`
    SteamStorageUsage = "steam.storage.usage": StorageUsageParams => StorageUsage;
    /// `steam.storage.clear {kind, appids} -> {appids, bytes}`
    SteamStorageClear = "steam.storage.clear": StorageClearParams => StorageCleared;
    /// `steam.movies.set {movie, path}`
    SteamMoviesSet = "steam.movies.set": MovieSetParams => Empty;
    /// `steam.movies.reset {movie}`
    SteamMoviesReset = "steam.movies.reset": MovieResetParams => Empty;
    /// `steam.home.suggest {appid, text}`
    SteamHomeSuggest = "steam.home.suggest": HomeSuggestParams => Empty;
    /// `steam.home.clear {}`
    SteamHomeClear = "steam.home.clear": Empty => Empty;
    /// `system.info {} -> {..}`
    SystemInfo = "system.info": Empty => super::SystemInfo;
    /// `system.hardware.get {} -> {provider, knobs}` (Phase H)
    SystemHardwareGet = "system.hardware.get": Empty => HardwareState;
    /// `system.hardware.release {knobs?}` (Phase H)
    SystemHardwareRelease = "system.hardware.release": HardwareReleaseParams => Empty;
    /// `system.sensors.read {gpuClocks?} -> {cpuTempC?, gpu?, throttle?, fanRpm?, battery?}`
    SystemSensorsRead = "system.sensors.read": SensorsParams => Sensors;
    /// `system.tdp.get {} -> {watts, min, max}` (or `ENOTSUP`)
    SystemTdpGet = "system.tdp.get": Empty => Tdp;
    /// `system.tdp.set {watts}`
    SystemTdpSet = "system.tdp.set": TdpSetParams => Empty;
    /// `system.gpu.get {} -> {level, levels, clockMhz?, min?, max?}`
    SystemGpuGet = "system.gpu.get": Empty => GpuState;
    /// `system.gpu.set {level, clockMhz?}`
    SystemGpuSet = "system.gpu.set": GpuSetParams => Empty;
    /// `system.gpu.powerProfile.get {} -> {profile, available}` (Phase H)
    SystemGpuPowerProfileGet = "system.gpu.powerProfile.get": Empty => Profile;
    /// `system.gpu.powerProfile.set {profile}` (Phase H)
    SystemGpuPowerProfileSet = "system.gpu.powerProfile.set": ProfileSetParams => Empty;
    /// `system.gpu.range.get {} -> {minMhz, maxMhz, floorMhz, ceilMhz}` (Phase H)
    SystemGpuRangeGet = "system.gpu.range.get": Empty => GpuRange;
    /// `system.gpu.range.set {minMhz, maxMhz}` (Phase H)
    SystemGpuRangeSet = "system.gpu.range.set": GpuRangeSetParams => Empty;
    /// `system.profile.get {} -> {profile, available}`
    SystemProfileGet = "system.profile.get": Empty => Profile;
    /// `system.profile.set {profile}`
    SystemProfileSet = "system.profile.set": ProfileSetParams => Empty;
    /// `system.cpuBoost.get {} -> {enabled}`
    SystemCpuBoostGet = "system.cpuBoost.get": Empty => CpuBoost;
    /// `system.cpuBoost.set {enabled}`
    SystemCpuBoostSet = "system.cpuBoost.set": CpuBoost => Empty;
    /// `system.cpuGovernor.get {} -> {governor, available}` (Phase H)
    SystemCpuGovernorGet = "system.cpuGovernor.get": Empty => Governor;
    /// `system.cpuGovernor.set {governor}` (Phase H)
    SystemCpuGovernorSet = "system.cpuGovernor.set": GovernorSetParams => Empty;
    /// `system.energy.get {} -> {profile, available, held, degraded?}` (Phase H)
    SystemEnergyGet = "system.energy.get": Empty => Energy;
    /// `system.energy.set {profile}` (Phase H)
    SystemEnergySet = "system.energy.set": EnergySetParams => Empty;
    /// `system.boost.get {} -> {mode, modes, watts, offsetW, min, max, offsetMax, effective}` (Phase H)
    SystemBoostGet = "system.boost.get": Empty => Boost;
    /// `system.boost.set {mode, watts?, offsetW?}` (Phase H)
    SystemBoostSet = "system.boost.set": BoostSetParams => Empty;
    /// `system.epp.get {} -> {byType, types, available}` (Phase H)
    SystemEppGet = "system.epp.get": Empty => Epp;
    /// `system.epp.set {byType}` (Phase H)
    SystemEppSet = "system.epp.set": EppSetParams => Empty;
    /// `system.cpuLimits.get {} -> {..}` (Phase H)
    SystemCpuLimitsGet = "system.cpuLimits.get": Empty => CpuLimits;
    /// `system.cpuLimits.set {maxPerfPct?, minPerfPct?, coreTypeMaxMhz?}` (Phase H)
    SystemCpuLimitsSet = "system.cpuLimits.set": CpuLimitsSetParams => Empty;
    /// `system.socBalance.get {} -> {..}` (Phase H)
    SystemSocBalanceGet = "system.socBalance.get": Empty => SocBalance;
    /// `system.socBalance.set {balance, offset}` (Phase H)
    SystemSocBalanceSet = "system.socBalance.set": SocBalanceSetParams => Empty;
    /// `system.power.conflicts {} -> [{id, name, kind, unit?, active, how}]`
    SystemPowerConflicts = "system.power.conflicts": Empty => Vec<PowerConflict>;
    /// `system.chargeLimit.get {} -> {percent, min, max}`
    SystemChargeLimitGet = "system.chargeLimit.get": Empty => ChargeLimit;
    /// `system.chargeLimit.set {percent}`
    SystemChargeLimitSet = "system.chargeLimit.set": ChargeLimitSetParams => Empty;
    /// `system.chargeBehaviour.get {} -> {value, available}` (Phase H)
    SystemChargeBehaviourGet = "system.chargeBehaviour.get": Empty => ChargeBehaviour;
    /// `system.chargeBehaviour.set {value}` (Phase H)
    SystemChargeBehaviourSet = "system.chargeBehaviour.set": ChargeBehaviourSetParams => Empty;
    /// `system.fan.get {} -> {mode, modes, reverted?}` (Phase H)
    SystemFanGet = "system.fan.get": Empty => Fan;
    /// `system.fan.set {mode}` (Phase H)
    SystemFanSet = "system.fan.set": FanSetParams => Empty;
    /// `system.profiles.get {} -> {rules, active}` (Phase H)
    SystemProfilesGet = "system.profiles.get": Empty => Profiles;
    /// `system.profiles.set {rules}` (Phase H)
    SystemProfilesSet = "system.profiles.set": ProfilesSetParams => Empty;
    /// `system.profiles.clear {}` (Phase H)
    SystemProfilesClear = "system.profiles.clear": Empty => Empty;
    /// `system.bluetooth.get {} -> {available, powered, devices}`
    SystemBluetoothGet = "system.bluetooth.get": Empty => BluetoothState;
    /// `system.bluetooth.set {powered}`
    SystemBluetoothSet = "system.bluetooth.set": BluetoothSetParams => Empty;
    /// `system.bluetooth.connect {address, connected}`
    SystemBluetoothConnect = "system.bluetooth.connect": BluetoothConnectParams => Empty;
    /// `display.look.set {id}`
    DisplayLookSet = "display.look.set": LookSetParams => Empty;
    /// `display.look.clear {}`
    DisplayLookClear = "display.look.clear": Empty => Empty;
    /// `session.env.read {source} -> {NAME: value}`
    SessionEnvRead = "session.env.read": EnvReadParams => BTreeMap<String, String>;
    /// `systemd.user.units {} -> [{unit, load, active, file}]`
    SystemdUserUnits = "systemd.user.units": Empty => Vec<UnitState>;
    /// `clipboard.write {text}`
    ClipboardWrite = "clipboard.write": ClipboardParams => Empty;
    /// `steam.call {method, args?} -> any`
    SteamCall = "steam.call": SteamCallParams => Value;
    /// `steam.store.get {store, path} -> any`
    SteamStoreGet = "steam.store.get": SteamStoreGetParams => Value;
    /// `steam.unregister {handle} -> {}` (Phase D)
    SteamUnregister = "steam.unregister": SteamUnregisterParams => Empty;
    /// `ui.refresh {surface, id, inst} -> {}`
    UiRefresh = "ui.refresh": UiRefreshParams => Empty;
    /// `ui.confirm {title, body, lines?, ok, cancel?, destructive?} -> bool`
    UiConfirm = "ui.confirm": ConfirmParams => bool;
    /// `ui.details {title, body, lines?} -> {}`
    UiDetails = "ui.details": DetailsParams => Empty;
    /// `ui.modal.open {surface, id, inst, tree} -> {modalId}`
    UiModalOpen = "ui.modal.open": ModalOpenParams => ModalId;
    /// `ui.modal.close {modalId} -> {}`
    UiModalClose = "ui.modal.close": ModalId => Empty;
    /// `ui.openUrl {url} -> {opened}`
    UiOpenUrl = "ui.openUrl": OpenUrlParams => Opened;
    /// `ui.navigate {path?, back?, closeSideMenus?} -> {}` (Phase D)
    UiNavigate = "ui.navigate": NavigateParams => Empty;
    /// `ui.styles {sheets} -> {}` (Phase D)
    UiStyles = "ui.styles": StylesParams => Empty;
    /// `ui.ref {surface, id, inst?, key, op, args?} -> {}` (Phase D)
    UiRef = "ui.ref": RefParams => Empty;
    /// `backend.call {method, args?} | {method, kwargs} -> any` (Phase D)
    BackendCall = "backend.call": BackendCallParams => Value;
    /// `actions.run {id} -> {code, stdout, stderr, truncated}` (Phase D)
    ActionsRun = "actions.run": ActionRunParams => ActionRunResult;
    }
}

pub use methods::{normalize_params, normalize_result, METHOD_NAMES};

mod hw;
pub use hw::*;

#[cfg(test)]
mod tests;
