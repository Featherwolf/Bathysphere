// SPDX-License-Identifier: MIT
//! The plugin-callable allowlist (§7.2) and the L2 contract it is checked against (§7).
//!
//! `steam.call` and `steam.store.get` accept only entries of `crates/bathys-steam/plugin-callable.json`
//! (schema `bathysphere.plugin-callable/1`). [`PluginCallable::parse`] decodes the file strictly and
//! refuses an entry that breaks a rule this crate can check on its own (the read-only name rule, the
//! never-list, the permission); [`PluginCallable::check_against`] adds the contract rules (every
//! method in the contract with a known arity, every store a §7 store). [`check_call`] and
//! [`check_store_get`] are hostd's per-call checks; [`scrub_result`] is its second look at what the
//! shim serialised.
//!
//! The never-list cannot be checked completely by name: "any method or member that returns data a
//! §3.3 permission gates beyond its entry's permission" is the maintainer's review. What can be
//! checked by name is: [`NEVER_NAMESPACES`], [`NEVER_WRITES_IN`], [`NEVER_METHODS`],
//! [`NEVER_METHOD_PREFIXES`], the System power/format/reboot words, OS-branch methods, launch-option
//! methods, shortcut data without `steam.shortcuts.read`, and [`NEVER_WORDS`].

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::manifest::Permission;
use crate::rpc::{ErrorCode, RpcError};

/// Schema id of `plugin-callable.json`.
pub const SCHEMA: &str = "bathysphere.plugin-callable/1";
/// Schema id of compat-ci's `contract.json`.
pub const CONTRACT_SCHEMA: &str = "bathysphere.l2-contract/1";
/// `steam.call` takes at most this many args.
pub const MAX_ARGS: usize = 16;
/// A `steam.store.get` path has at most this many segments (one plus `{0,7}`).
pub const MAX_PATH_SEGMENTS: usize = 8;
/// The serialised result is at most 256 KiB …
pub const MAX_RESULT_BYTES: usize = 256 * 1024;
/// … at most this deep …
pub const MAX_RESULT_DEPTH: usize = 8;
/// … and the shim visits at most this many values.
pub const MAX_VISITED_VALUES: usize = 20_000;
/// The shim serialises in slices of at most this long.
pub const SERIALISE_SLICE_MS: u64 = 20;

/// The 13 core stores and globals on `window` (§7, the list in `tools/compat-ci`).
pub const CORE_STORES: [&str; 13] = [
    "SteamUIStore",
    "App",
    "uiStore",
    "settingsStore",
    "appStore",
    "collectionStore",
    "appDetailsStore",
    "g_PopupManager",
    "LocalizationManager",
    "friendStore",
    "appAchievementProgressCache",
    "securitystore",
    "FocusNavController",
];

/// The store `stores` never lists.
pub const NEVER_STORE: &str = "securitystore";

/// A method name after the namespace must start with one of these, followed by an uppercase
/// ASCII letter (`^(Get|Is|Has|BIs|BHas|BCan)[A-Z]`).
pub const READ_PREFIXES: [&str; 6] = ["Get", "Is", "Has", "BIs", "BHas", "BCan"];

/// Names containing one of these, ASCII case-insensitively, are never callable; the same words are
/// matched against every `steam.store.get` path segment and every key met while serialising.
pub const NEVER_WORDS: [&str; 15] = [
    "Secret",
    "Token",
    "Password",
    "Credential",
    "SteamGuard",
    "Cookie",
    "AuthSession",
    "AccountName",
    "Login",
    "Email",
    "Phone",
    "Wallet",
    "Payment",
    "Purchase",
    "Machine",
];

/// Whole namespaces that are never callable.
pub const NEVER_NAMESPACES: [&str; 5] = ["Console", "Auth", "Messaging", "WebChat", "Parental"];

/// Namespaces whose writes are never callable (the read-only rule refuses writes everywhere; these
/// are listed so that the never-list stays explicit).
pub const NEVER_WRITES_IN: [&str; 6] = ["User", "Updates", "FamilySharing", "InstallFolder", "Downloads", "Settings"];

/// Methods that are never callable.
pub const NEVER_METHODS: [&str; 9] = [
    "User.GetLoginUsers",
    "Browser.OpenDevTools",
    "URL.ExecuteSteamURL",
    "Apps.AddShortcut",
    "Apps.RemoveShortcut",
    "Apps.SetAppLaunchOptions",
    "Apps.GetLaunchOptionsForApp",
    "Apps.CreateDesktopShortcutForApp",
    "Apps.InstallFlatpakAppAndCreateShortcut",
];

/// Method prefixes that are never callable (`Apps.SetShortcut*`, `RemotePlay.Install*`).
pub const NEVER_METHOD_PREFIXES: [&str; 2] = ["Apps.SetShortcut", "RemotePlay.Install"];

/// Words that make a `System.*` method a power, format or reboot method.
pub const SYSTEM_POWER_WORDS: [&str; 7] = ["Shutdown", "Restart", "Reboot", "Suspend", "Format", "Power", "Sleep"];

/// A method whose name contains this (any namespace) is an OS-branch method.
pub const OS_BRANCH_WORD: &str = "OSBranch";

/// Path segments that are refused with `EINVAL`.
pub const FORBIDDEN_SEGMENTS: [&str; 3] = ["__proto__", "prototype", "constructor"];

/// The §7.2 host-internal methods: the shim uses them for hostd; plugins cannot name them.
/// `packages/shim/src/host-internal.json` lists the same names (a test compares them).
pub const HOST_INTERNAL_METHODS: [&str; 5] = [
    "Apps.SetAppLaunchOptions",
    "Apps.RegisterForAppDetails",
    "GameSessions.RegisterForAppLifetimeNotifications",
    // `steam.suspend` and `steam.resume`: the L2 contract's suspend and resume registrations.
    "User.RegisterForPrepareForSystemSuspendProgress",
    "User.RegisterForResumeSuspendedGamesProgress",
];

/// The §7.2 host-internal store reads, as `(store, members)`: Steam's main window through
/// `g_PopupManager` (`GetPopups`, `GetName`, and that window's `location` and `navigation`, the
/// route watch for `gamePage.opened`/`gamePage.closed`), and the running app from `SteamUIStore`
/// (`MainRunningAppID`, or `m_runningAppIDs` where the getter is missing). Plugins cannot name
/// them: `g_PopupManager` is not a §7 store at all, and the `SteamUIStore` members are refused
/// ([`member_never`]).
pub const HOST_INTERNAL_STORES: &[(&str, &[&str])] = &[
    ("g_PopupManager", &["GetPopups", "GetName", "window.location", "window.navigation"]),
    ("SteamUIStore", &["MainRunningAppID", "m_runningAppIDs"]),
];

/// The §7 SharedJSContext globals the shim reads for hostd: `CLSTAMP` (read only; `hello.steamBuild`,
/// and its property kind tells `hello.bundler`), and SharedJSContext's own `location` and
/// `navigation` (the route watch where Steam's router keeps its history there instead of in the
/// main window).
pub const HOST_INTERNAL_GLOBALS: [&str; 3] = ["CLSTAMP", "location", "navigation"];

/// Is `path` of `store` a host-internal member (one of [`HOST_INTERNAL_STORES`], or a path
/// below one)?
pub fn is_host_internal_member(store: &str, path: &str) -> bool {
    HOST_INTERNAL_STORES
        .iter()
        .any(|(s, members)| *s == store && members.iter().any(|m| path == *m || path.strip_prefix(m).is_some_and(|r| r.starts_with('.'))))
}

fn contains_ci(hay: &str, needle: &str) -> bool {
    hay.as_bytes().windows(needle.len()).any(|w| w.eq_ignore_ascii_case(needle.as_bytes()))
}

/// The never-list word `name` contains (ASCII case-insensitively), if any.
pub fn never_word(name: &str) -> Option<&'static str> {
    NEVER_WORDS.iter().copied().find(|w| contains_ci(name, w))
}

/// Is `s` a JavaScript identifier of the §5.3 path grammar (`[A-Za-z_$][A-Za-z0-9_$]*`)?
pub fn is_js_ident(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_alphabetic() || b[0] == b'_' || b[0] == b'$')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'$')
}

/// Check a `steam.store.get` path's syntax (`ident(.ident){0,7}`) and refuse `__proto__`,
/// `prototype` and `constructor` (all `EINVAL`).
pub fn check_store_path_syntax(path: &str) -> Result<(), &'static str> {
    let segs: Vec<&str> = path.split('.').collect();
    if segs.len() > MAX_PATH_SEGMENTS {
        return Err("`path` has at most 8 segments");
    }
    if !segs.iter().all(|s| is_js_ident(s)) {
        return Err("`path` must be dotted identifiers");
    }
    if segs.iter().any(|s| FORBIDDEN_SEGMENTS.contains(s)) {
        return Err("`path` must not name __proto__, prototype or constructor");
    }
    Ok(())
}

/// Is `method` (`Namespace.Method`) read-only by the §7.2 name rule?
pub fn is_read_only_name(method: &str) -> bool {
    let Some((_, m)) = method.split_once('.') else { return false };
    READ_PREFIXES.iter().any(|p| m.strip_prefix(p).is_some_and(|rest| rest.as_bytes().first().is_some_and(u8::is_ascii_uppercase)))
}

/// Why a method or store member is on the never-list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NeverReason {
    /// A never-listed namespace.
    Namespace(&'static str),
    /// A write in a namespace whose writes are never-listed.
    WriteIn(&'static str),
    /// A never-listed method.
    Method(&'static str),
    /// A never-listed method prefix.
    Prefix(&'static str),
    /// A System power, format or reboot method.
    SystemPower,
    /// An OS-branch method.
    OsBranch,
    /// Returns launch options (gated by `steam.apps.launchOptions`, read only through the
    /// host-internal list).
    LaunchOptions,
    /// The name contains a never-list word.
    Word(&'static str),
    /// `securitystore`.
    SecurityStore,
    /// A §7.2 host-internal method or store.
    HostInternal,
}

impl std::fmt::Display for NeverReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NeverReason::Namespace(n) => write!(f, "`{n}.*` is never callable"),
            NeverReason::WriteIn(n) => write!(f, "writes in `{n}.*` are never callable"),
            NeverReason::Method(m) => write!(f, "`{m}` is never callable"),
            NeverReason::Prefix(p) => write!(f, "`{p}*` is never callable"),
            NeverReason::SystemPower => f.write_str("System power, format and reboot methods are never callable"),
            NeverReason::OsBranch => f.write_str("OS-branch methods are never callable"),
            NeverReason::LaunchOptions => f.write_str("launch options are read only by the host"),
            NeverReason::Word(w) => write!(f, "names containing `{w}` are never callable"),
            NeverReason::SecurityStore => f.write_str("`securitystore` is never listed"),
            NeverReason::HostInternal => f.write_str("host-internal; plugins cannot name it"),
        }
    }
}

/// The never-list rule `method` (`Namespace.Method`) breaks, if any.
pub fn method_never(method: &str) -> Option<NeverReason> {
    let (ns, m) = method.split_once('.')?;
    if let Some(n) = NEVER_NAMESPACES.iter().find(|n| **n == ns) {
        return Some(NeverReason::Namespace(n));
    }
    if let Some(n) = NEVER_METHODS.iter().find(|n| **n == method) {
        return Some(NeverReason::Method(n));
    }
    if let Some(p) = NEVER_METHOD_PREFIXES.iter().find(|p| method.starts_with(**p)) {
        return Some(NeverReason::Prefix(p));
    }
    if let Some(n) = NEVER_WRITES_IN.iter().find(|n| **n == ns) {
        if !is_read_only_name(method) {
            return Some(NeverReason::WriteIn(n));
        }
    }
    if ns == "System" && SYSTEM_POWER_WORDS.iter().any(|w| contains_ci(m, w)) {
        return Some(NeverReason::SystemPower);
    }
    if contains_ci(method, OS_BRANCH_WORD) {
        return Some(NeverReason::OsBranch);
    }
    if contains_ci(method, "LaunchOption") {
        return Some(NeverReason::LaunchOptions);
    }
    if HOST_INTERNAL_METHODS.contains(&method) {
        return Some(NeverReason::HostInternal);
    }
    never_word(method).map(NeverReason::Word)
}

/// The never-list rule one name breaks as a `steam.store.get` path segment or as a key met while
/// serialising a result: a never-list word, or launch options (gated by
/// `steam.apps.launchOptions`, which no allowlist entry can carry).
pub fn key_never(name: &str) -> Option<NeverReason> {
    if let Some(w) = never_word(name) {
        return Some(NeverReason::Word(w));
    }
    contains_ci(name, "LaunchOption").then_some(NeverReason::LaunchOptions)
}

/// The never-list rule a store member path breaks, if any (per segment, and the store itself).
pub fn member_never(store: &str, path: &str) -> Option<NeverReason> {
    if store == NEVER_STORE {
        return Some(NeverReason::SecurityStore);
    }
    if let Some(w) = never_word(store) {
        return Some(NeverReason::Word(w));
    }
    if is_host_internal_member(store, path) {
        return Some(NeverReason::HostInternal);
    }
    path.split('.').find_map(key_never)
}

/// The permission a name implies beyond `steam.apps.read`: shortcut data needs
/// `steam.shortcuts.read`.
pub fn implied_permission(name: &str) -> Option<Permission> {
    contains_ci(name, "Shortcut").then_some(Permission::SteamShortcutsRead)
}

/// One allowlist entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Why plugins need it (reviewed by a maintainer).
    pub reason: String,
    /// The host version that added it (`MAJOR.MINOR` or `MAJOR.MINOR.PATCH`).
    pub since: String,
    /// The narrowest §3.3 permission whose data it returns.
    pub permission: Permission,
}

/// `plugin-callable.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PluginCallable {
    /// [`SCHEMA`].
    pub schema: String,
    /// `Namespace.Method` → entry.
    pub methods: BTreeMap<String, Entry>,
    /// store → member path → entry.
    pub stores: BTreeMap<String, BTreeMap<String, Entry>>,
}

/// One problem with an allowlist entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallableIssue {
    /// `methods.<name>`, `stores.<store>.<path>` or `schema`.
    pub at: String,
    /// What is wrong.
    pub message: String,
}

impl std::fmt::Display for CallableIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.at, self.message)
    }
}

/// Why `plugin-callable.json` was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CallableError {
    /// Not valid JSON of the shape.
    #[error("plugin-callable.json: {0}")]
    Decode(String),
    /// Entries break §7.2 rules.
    #[error("plugin-callable.json: {}", .0.iter().map(ToString::to_string).collect::<Vec<_>>().join("; "))]
    Rules(Vec<CallableIssue>),
}

fn is_since(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    (2..=3).contains(&parts.len())
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()) && (p.len() == 1 || !p.starts_with('0')))
}

fn check_entry(at: &str, e: &Entry, name: &str, out: &mut Vec<CallableIssue>) {
    let issue = |m: String| CallableIssue { at: at.to_owned(), message: m };
    if e.reason.trim().is_empty() || e.reason.chars().count() > 500 || crate::rules::has_control(&e.reason) {
        out.push(issue("`reason` must be 1–500 chars of text".into()));
    }
    if !is_since(&e.since) {
        out.push(issue("`since` must be a host version like `1.1`".into()));
    }
    if e.permission == Permission::SteamShim {
        out.push(issue("`permission` names the data the entry returns, not `steam.shim`".into()));
    }
    if let Some(p) = implied_permission(name) {
        if e.permission != p {
            out.push(issue(format!("returns data `{p}` gates: `permission` must be `{p}`")));
        }
    }
}

impl PluginCallable {
    /// Decode and check the file on its own (everything but the contract).
    pub fn parse(json: &str) -> Result<PluginCallable, CallableError> {
        let v: Value = serde_json::from_str(json).map_err(|e| CallableError::Decode(e.to_string()))?;
        Self::from_value(v)
    }

    /// [`PluginCallable::parse`] from a value.
    pub fn from_value(v: Value) -> Result<PluginCallable, CallableError> {
        crate::strict::check_nulls(&v, &[]).map_err(CallableError::Decode)?;
        let list: PluginCallable = serde_json::from_value(v).map_err(|e| CallableError::Decode(e.to_string()))?;
        let issues = list.issues();
        if issues.is_empty() {
            Ok(list)
        } else {
            Err(CallableError::Rules(issues))
        }
    }

    /// Every rule an entry breaks without looking at the contract.
    pub fn issues(&self) -> Vec<CallableIssue> {
        let mut out = Vec::new();
        if self.schema != SCHEMA {
            out.push(CallableIssue { at: "schema".into(), message: format!("must be `{SCHEMA}`") });
        }
        for (name, e) in &self.methods {
            let at = format!("methods.{name}");
            if !crate::rpc::broker::is_steam_method_name(name) {
                out.push(CallableIssue { at: at.clone(), message: "not a `Namespace.Method` name".into() });
                continue;
            }
            if !is_read_only_name(name) {
                out.push(CallableIssue {
                    at: at.clone(),
                    message: "v1.1 lists read-only methods only (`^(Get|Is|Has|BIs|BHas|BCan)[A-Z]`)".into(),
                });
            }
            if let Some(r) = method_never(name) {
                out.push(CallableIssue { at: at.clone(), message: r.to_string() });
            }
            check_entry(&at, e, name, &mut out);
        }
        for (store, members) in &self.stores {
            if !CORE_STORES.contains(&store.as_str()) {
                out.push(CallableIssue { at: format!("stores.{store}"), message: "not one of the 13 §7 stores".into() });
            }
            if members.is_empty() {
                out.push(CallableIssue { at: format!("stores.{store}"), message: "lists no member".into() });
            }
            for (path, e) in members {
                let at = format!("stores.{store}.{path}");
                if let Err(m) = check_store_path_syntax(path) {
                    out.push(CallableIssue { at: at.clone(), message: m.into() });
                    continue;
                }
                if let Some(r) = member_never(store, path) {
                    out.push(CallableIssue { at: at.clone(), message: r.to_string() });
                }
                check_entry(&at, e, path, &mut out);
            }
        }
        out
    }

    /// The contract rules: a method must be in the contract with a known arity, and take no
    /// callback; a store must be a contract store.
    pub fn check_against(&self, contract: &L2Contract) -> Vec<CallableIssue> {
        let mut out = Vec::new();
        for name in self.methods.keys() {
            let at = format!("methods.{name}");
            match contract.methods.get(name) {
                None => out.push(CallableIssue { at, message: "not in the L2 contract".into() }),
                Some(m) if m.arity_range().is_none() => {
                    out.push(CallableIssue { at, message: "the contract has no known arity for it".into() })
                }
                Some(_) if name.split_once('.').is_some_and(|(_, m)| m.starts_with("Register")) => {
                    out.push(CallableIssue { at, message: "takes a callback".into() })
                }
                Some(_) => {}
            }
        }
        for store in self.stores.keys() {
            if !contract.stores.iter().any(|s| s == store) {
                out.push(CallableIssue { at: format!("stores.{store}"), message: "not a contract store".into() });
            }
        }
        out
    }

    /// The entries of `store` whose member path `path` equals or extends (segment-wise), most
    /// general first.
    pub fn store_entries<'a>(&'a self, store: &str, path: &'a str) -> impl Iterator<Item = (&'a str, &'a Entry)> + 'a {
        let members = self.stores.get(store);
        members.into_iter().flat_map(|m| m.iter()).filter_map(move |(member, e)| {
            let covered = path == member || path.strip_prefix(member.as_str()).is_some_and(|rest| rest.starts_with('.'));
            covered.then_some((member.as_str(), e))
        })
    }
}

/// One contract method.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractMethod {
    /// Argument counts at Valve's call sites (empty: unknown).
    pub arity: Vec<u32>,
    /// Also called with a spread argument.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spread: bool,
}

impl ContractMethod {
    /// `(min, max)` of the observed argument counts; `None` when unknown.
    pub fn arity_range(&self) -> Option<(u32, u32)> {
        Some((*self.arity.iter().min()?, *self.arity.iter().max()?))
    }
}

/// The Steam build a contract was generated from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContractBuild {
    /// CLSTAMP.
    pub clstamp: String,
    /// `webpack` or `vite`.
    pub bundler: crate::api::Bundler,
}

/// The parts of compat-ci's `contract.json` hostd and this crate use (other keys are compat-ci's
/// and ignored).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct L2Contract {
    /// [`CONTRACT_SCHEMA`].
    pub schema: String,
    /// The build.
    pub steam_build: ContractBuild,
    /// `Namespace.Method` → method.
    pub methods: BTreeMap<String, ContractMethod>,
    /// The core stores.
    pub stores: Vec<String>,
}

impl L2Contract {
    /// Decode `contract.json`.
    pub fn parse(json: &str) -> Result<L2Contract, CallableError> {
        let c: L2Contract = serde_json::from_str(json).map_err(|e| CallableError::Decode(e.to_string()))?;
        if c.schema != CONTRACT_SCHEMA {
            return Err(CallableError::Decode(format!("contract schema must be `{CONTRACT_SCHEMA}`")));
        }
        Ok(c)
    }
}

/// hostd's `steam.call` check (§5.3, §7.2), in the spec's order: not on the allowlist, a
/// host-internal or never-listed method, or a permission the plugin lacks → `EPERM`; not in the
/// running build's contract → `ENOTSUP`; more than 16 args or a count outside the contract arity
/// → `EINVAL`. `holds` answers whether the plugin was granted a permission. `contract` is `None`
/// while the shim reported no contract (then `ENOTSUP`).
pub fn check_call<'a>(
    list: &'a PluginCallable,
    contract: Option<&L2Contract>,
    holds: impl Fn(Permission) -> bool,
    method: &str,
    args: usize,
) -> Result<&'a Entry, RpcError> {
    let entry = list.methods.get(method).ok_or_else(|| RpcError::new(ErrorCode::Eperm, format!("`{method}` is not plugin-callable")))?;
    if let Some(r) = method_never(method) {
        return Err(RpcError::new(ErrorCode::Eperm, r.to_string()));
    }
    if !holds(Permission::SteamShim) || !holds(entry.permission) {
        return Err(RpcError::new(ErrorCode::Eperm, format!("`{method}` needs `steam.shim` and `{}`", entry.permission)));
    }
    let m = contract
        .and_then(|c| c.methods.get(method))
        .ok_or_else(|| RpcError::new(ErrorCode::Enotsup, format!("`{method}` is not in this Steam build's contract")))?;
    if args > MAX_ARGS {
        return Err(RpcError::invalid("at most 16 args"));
    }
    match m.arity_range() {
        Some((lo, hi)) if (lo as usize..=hi as usize).contains(&args) => Ok(entry),
        Some((lo, hi)) => Err(RpcError::invalid(if lo == hi {
            format!("`{method}` takes {lo} args")
        } else {
            format!("`{method}` takes {lo} to {hi} args")
        })),
        None => Err(RpcError::new(ErrorCode::Enotsup, format!("`{method}` has no known arity on this Steam build"))),
    }
}

/// hostd's `steam.store.get` check (§5.3, §7.2): bad syntax or `__proto__`/`prototype`/
/// `constructor` → `EINVAL`; a store that is not a §7 store → `EINVAL`; a store without entries,
/// a never-list segment, a path that is not an allowlisted member or under one, or a missing
/// permission → `EPERM`. The plugin must hold `steam.shim` and the permission of every entry the
/// path falls under. Returns the most specific entry.
pub fn check_store_get<'a>(
    list: &'a PluginCallable,
    holds: impl Fn(Permission) -> bool,
    store: &str,
    path: &'a str,
) -> Result<&'a Entry, RpcError> {
    check_store_path_syntax(path).map_err(RpcError::invalid)?;
    if !CORE_STORES.contains(&store) {
        return Err(RpcError::invalid(format!("`{store}` is not a Steam store")));
    }
    if !list.stores.contains_key(store) {
        return Err(RpcError::new(ErrorCode::Eperm, format!("`{store}` has no plugin-callable members")));
    }
    if let Some(r) = member_never(store, path) {
        return Err(RpcError::new(ErrorCode::Eperm, r.to_string()));
    }
    let entries: Vec<(&str, &Entry)> = list.store_entries(store, path).collect();
    let Some((_, most)) = entries.iter().max_by_key(|(m, _)| m.len()) else {
        return Err(RpcError::new(ErrorCode::Eperm, format!("`{store}.{path}` is not plugin-callable")));
    };
    if !holds(Permission::SteamShim) || entries.iter().any(|(_, e)| !holds(e.permission)) {
        return Err(RpcError::new(ErrorCode::Eperm, format!("`{store}.{path}` needs `steam.shim` and `{}`", most.permission)));
    }
    Ok(most)
}

/// hostd's second look at a serialised `steam.call` or `steam.store.get` result: removes object
/// keys that [`key_never`] refuses (a never-list word or launch options; the shim already left
/// them out), and refuses a result deeper than 8 (`EINTERNAL`, the shim broke the rule) or larger
/// than 256 KiB as the shim's JavaScript wrote it (`EQUOTA`).
pub fn scrub_result(v: &mut Value) -> Result<(), RpcError> {
    fn walk(v: &mut Value, depth: usize) -> Result<(), RpcError> {
        // Depth counts containers: a scalar at the top is depth 0, `{}` is depth 1.
        match v {
            Value::Array(a) => {
                if depth + 1 > MAX_RESULT_DEPTH {
                    return Err(RpcError::new(ErrorCode::Einternal, "shim result deeper than 8"));
                }
                a.iter_mut().try_for_each(|x| walk(x, depth + 1))
            }
            Value::Object(m) => {
                if depth + 1 > MAX_RESULT_DEPTH {
                    return Err(RpcError::new(ErrorCode::Einternal, "shim result deeper than 8"));
                }
                m.retain(|k, _| key_never(k).is_none());
                m.values_mut().try_for_each(|x| walk(x, depth + 1))
            }
            _ => Ok(()),
        }
    }
    walk(v, 0)?;
    if crate::strict::js_json_len(v) > MAX_RESULT_BYTES {
        return Err(RpcError::new(ErrorCode::Equota, "result larger than 256 KiB"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const CONTRACT: &str = include_str!("../../../tools/compat-ci/contract.json");

    fn spec_72() -> String {
        let spec = include_str!("../../../docs/spec/SPEC.md");
        let s = &spec[spec.find("### 7.2 Plugin-callable allowlist").unwrap()..spec.find("### 7.3").unwrap()];
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn sample() -> Value {
        json!({
            "schema": SCHEMA,
            "methods": {
                "Apps.GetFriendAchievementsForApp": {"reason": "show friends' progress", "since": "1.1", "permission": "steam.apps.read"},
                "System.GetSystemInfo": {"reason": "device panels", "since": "1.1", "permission": "system.info"}
            },
            "stores": {
                "appStore": {"m_mapApps": {"reason": "library views", "since": "1.1", "permission": "steam.apps.read"}},
                "uiStore": {"m_eDisplayMode": {"reason": "layout", "since": "1.1.0", "permission": "steam.apps.read"}}
            }
        })
    }

    fn list() -> PluginCallable {
        PluginCallable::from_value(sample()).unwrap()
    }

    #[test]
    fn spec_lists_match() {
        let s = spec_72();
        for n in NEVER_NAMESPACES {
            assert!(s.contains(&format!("`{n}.*`")), "{n}");
        }
        for n in NEVER_WRITES_IN {
            assert!(s.contains(&format!("writes in `{n}.*`")), "{n}");
        }
        for m in NEVER_METHODS {
            assert!(s.contains(&format!("`{m}`")), "{m}");
        }
        for p in NEVER_METHOD_PREFIXES {
            assert!(s.contains(&format!("`{p}*`")), "{p}");
        }
        for w in NEVER_WORDS {
            assert!(s.contains(&format!("`{w}`")), "{w}");
        }
        let words = &s[s.find("case-insensitively,").unwrap()..s.find("`stores` never lists").unwrap()];
        assert_eq!(words.matches('`').count() / 2, NEVER_WORDS.len(), "never-list word count");
        for p in READ_PREFIXES {
            assert!(s.contains(&format!("|{p}|")) || s.contains(&format!("({p}|")) || s.contains(&format!("|{p})")), "{p}");
        }
        for m in HOST_INTERNAL_METHODS.iter().filter(|m| !crate::awaiting_spec(m)) {
            assert!(s.contains(&format!("`{m}`")), "{m}");
        }
        assert!(s.contains("`stores` never lists `securitystore`"));
        assert!(s.contains(SCHEMA));
        let spec = include_str!("../../../docs/spec/SPEC.md");
        let s7 = &spec[spec.find("## 7. L2 contract").unwrap()..spec.find("### 7.1").unwrap()];
        for st in CORE_STORES {
            assert!(s7.contains(&format!("`{st}`")), "{st}");
        }
        assert!(s7.contains("The 13 core stores"));
        let s53 = &spec[spec.find("- `steam.store.get`: `store`").unwrap()..spec.find("- Serialising in Steam").unwrap()];
        for seg in FORBIDDEN_SEGMENTS {
            assert!(s53.contains(&format!("`{seg}`")), "{seg}");
        }
        assert!(s53.contains("{0,7}") && s53.contains("depth ≤ 8") && s53.contains("≤ 256 KiB"));
    }

    #[test]
    fn shim_host_internal_json_equals_proto() {
        // packages/shim/src/host-internal.json lists exactly the host-internal methods, store
        // members and globals of this module (§7.2).
        let v: Value = serde_json::from_str(include_str!("../../../packages/shim/src/host-internal.json")).unwrap();
        assert_eq!(v["schema"], "bathysphere.shim-host-internal/1");
        let keys = |o: &Value| -> Vec<String> {
            let mut k: Vec<String> = o.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        let mut methods: Vec<String> = HOST_INTERNAL_METHODS.iter().map(|m| (*m).to_owned()).collect();
        methods.sort();
        assert_eq!(keys(&v["methods"]), methods);
        let mut stores: Vec<String> = HOST_INTERNAL_STORES.iter().map(|(s, _)| (*s).to_owned()).collect();
        stores.sort();
        assert_eq!(keys(&v["stores"]), stores);
        for (store, members) in HOST_INTERNAL_STORES {
            let mut m: Vec<String> = members.iter().map(|m| (*m).to_owned()).collect();
            m.sort();
            assert_eq!(keys(&v["stores"][store]), m, "{store}");
        }
        let mut globals: Vec<String> = HOST_INTERNAL_GLOBALS.iter().map(|g| (*g).to_owned()).collect();
        globals.sort();
        assert_eq!(keys(&v["globals"]), globals);
    }

    #[test]
    fn host_internal_members_are_refused() {
        assert_eq!(member_never("SteamUIStore", "MainRunningAppID"), Some(NeverReason::HostInternal));
        assert_eq!(member_never("SteamUIStore", "m_runningAppIDs.size"), Some(NeverReason::HostInternal));
        assert_eq!(member_never("SteamUIStore", "MainRunningAppIDX"), None, "segment-wise");
        assert_eq!(member_never("g_PopupManager", "GetPopups"), Some(NeverReason::HostInternal));
        // The User registrations are refused twice over (writes in `User.*`, and host-internal).
        for m in HOST_INTERNAL_METHODS {
            assert!(method_never(m).is_some(), "{m}");
        }
        let mut l = list();
        l.stores
            .entry("SteamUIStore".into())
            .or_default()
            .insert("MainRunningAppID".into(), Entry { reason: "x".into(), since: "1.1".into(), permission: Permission::SteamAppsRead });
        let code = check_store_get(&l, |_| true, "SteamUIStore", "MainRunningAppID").unwrap_err().code;
        assert_eq!(code, ErrorCode::Eperm, "a host-internal member is refused even when listed");
    }

    #[test]
    fn real_contract_agrees() {
        let c = L2Contract::parse(CONTRACT).unwrap();
        let stores: Vec<&str> = c.stores.iter().map(String::as_str).collect();
        assert_eq!(stores, CORE_STORES, "§7 store list equals compat-ci's");
        // Every host-internal method is a contract method.
        let missing: Vec<&str> = HOST_INTERNAL_METHODS.iter().copied().filter(|m| !c.methods.contains_key(*m)).collect();
        assert!(missing.is_empty(), "{missing:?}");
        // The host-internal stores are §7 stores, except g_PopupManager (the main window).
        for (store, _) in HOST_INTERNAL_STORES {
            assert!(CORE_STORES.contains(store) || *store == "g_PopupManager", "{store}");
        }
        assert!(list().check_against(&c).is_empty(), "{:?}", list().check_against(&c));
        // The never-list leaves a sensible set of read-only methods with a known arity.
        let callable: Vec<&String> = c
            .methods
            .iter()
            .filter(|(k, v)| is_read_only_name(k) && method_never(k).is_none() && v.arity_range().is_some())
            .map(|(k, _)| k)
            .collect();
        assert!(callable.len() > 20, "{}", callable.len());
        for k in ["User.GetLoginUsers", "Auth.GetLocalHostname", "Apps.GetLaunchOptionsForApp", "Updates.GetCurrentOSBranch"] {
            assert!(!callable.iter().any(|c| c.as_str() == k), "{k}");
        }
        for (k, _) in c.methods.iter().filter(|(k, _)| k.starts_with("MachineStorage.") || k.starts_with("Console.")) {
            assert!(method_never(k).is_some(), "{k}");
        }
        for k in [
            "System.ShutdownPC",
            "System.RestartPC",
            "System.SuspendPC",
            "System.FormatStorage",
            "System.RebootToAlternateSystemPartition",
            "Updates.SelectOSBranch",
        ] {
            assert!(c.methods.contains_key(k), "{k}");
            assert!(method_never(k).is_some(), "{k}");
        }
    }

    #[test]
    fn loader_rules() {
        let mut bad = sample();
        bad["methods"]["Apps.SetAppResolutionOverride"] = json!({"reason": "x", "since": "1.1", "permission": "steam.apps.read"});
        bad["methods"]["User.GetLoginUsers"] = json!({"reason": "x", "since": "1.1", "permission": "steam.user.read"});
        bad["methods"]["Apps.GetShortcutData"] = json!({"reason": "x", "since": "1.1", "permission": "steam.apps.read"});
        bad["methods"]["Apps.GetCachedAppDetails"] = json!({"reason": "", "since": "v1", "permission": "steam.shim"});
        bad["methods"]["Auth.GetRefreshInfo"] = json!({"reason": "x", "since": "1.1", "permission": "steam.apps.read"});
        bad["stores"]["securitystore"] = json!({"x": {"reason": "x", "since": "1.1", "permission": "steam.apps.read"}});
        bad["stores"]["friendStore"] = json!({"m_strAccountName": {"reason": "x", "since": "1.1", "permission": "steam.user.read"},
                                             "a.__proto__": {"reason": "x", "since": "1.1", "permission": "steam.apps.read"}});
        bad["stores"]["windowStore"] = json!({});
        let Err(CallableError::Rules(issues)) = PluginCallable::from_value(bad) else { panic!() };
        let at = |a: &str| issues.iter().filter(|i| i.at == a).count();
        assert_eq!(at("methods.Apps.SetAppResolutionOverride"), 1, "{issues:?}");
        assert_eq!(at("methods.User.GetLoginUsers"), 1);
        assert_eq!(at("methods.Apps.GetShortcutData"), 1);
        assert_eq!(at("methods.Apps.GetCachedAppDetails"), 3);
        assert_eq!(at("methods.Auth.GetRefreshInfo"), 1);
        assert_eq!(at("stores.securitystore.x"), 1);
        assert_eq!(at("stores.friendStore.m_strAccountName"), 1);
        assert_eq!(at("stores.friendStore.a.__proto__"), 1);
        assert_eq!(at("stores.windowStore"), 2);
        for (v, what) in [
            (json!({"schema": SCHEMA, "methods": {}, "stores": {}, "extra": 1}), "unknown field"),
            (
                json!({"schema": SCHEMA, "methods": {"Apps.GetX": {"reason": "r", "since": "1.1", "permission": "nope"}}, "stores": {}}),
                "permission",
            ),
            (
                json!({"schema": SCHEMA, "methods": {"Apps.GetX": {"reason": "r", "since": "1.1", "permission": "steam.apps.read", "x": 1}}, "stores": {}}),
                "entry field",
            ),
            (json!({"schema": SCHEMA, "methods": null, "stores": {}}), "null"),
        ] {
            assert!(matches!(PluginCallable::from_value(v), Err(CallableError::Decode(_))), "{what}");
        }
        let Err(CallableError::Rules(i)) = PluginCallable::from_value(json!({"schema": "x/1", "methods": {}, "stores": {}})) else {
            panic!()
        };
        assert_eq!(i[0].at, "schema");
        let c = L2Contract::parse(CONTRACT).unwrap();
        let mut l = list();
        l.methods.insert("Apps.GetNope".into(), l.methods["System.GetSystemInfo"].clone());
        l.stores.insert("uiStore".into(), BTreeMap::new());
        let issues = l.check_against(&c);
        assert_eq!(issues.len(), 1, "{issues:?}");
    }

    #[test]
    fn call_checks() {
        let l = list();
        let c = L2Contract::parse(CONTRACT).unwrap();
        let all = |_: Permission| true;
        let m = "Apps.GetFriendAchievementsForApp";
        let (lo, _) = c.methods[m].arity_range().unwrap();
        assert!(check_call(&l, Some(&c), all, m, lo as usize).is_ok());
        let code = |r: Result<&Entry, RpcError>| r.unwrap_err().code;
        assert_eq!(code(check_call(&l, Some(&c), all, "Apps.GetLaunchOptionsForApp", 1)), ErrorCode::Eperm);
        assert_eq!(code(check_call(&l, Some(&c), all, "Apps.GetNothing", 0)), ErrorCode::Eperm);
        assert_eq!(code(check_call(&l, Some(&c), |p| p != Permission::SteamShim, m, lo as usize)), ErrorCode::Eperm);
        assert_eq!(code(check_call(&l, Some(&c), |p| p != Permission::SystemInfo, "System.GetSystemInfo", 0)), ErrorCode::Eperm);
        assert_eq!(code(check_call(&l, None, all, m, lo as usize)), ErrorCode::Enotsup);
        assert_eq!(code(check_call(&l, Some(&c), all, m, 17)), ErrorCode::Einval);
        assert_eq!(code(check_call(&l, Some(&c), all, m, lo as usize + 7)), ErrorCode::Einval);
        let mut c2 = c.clone();
        c2.methods.remove(m);
        assert_eq!(code(check_call(&l, Some(&c2), all, m, 1)), ErrorCode::Enotsup);
    }

    #[test]
    fn store_checks() {
        let l = list();
        let all = |_: Permission| true;
        let code = |r: Result<&Entry, RpcError>| r.unwrap_err().code;
        assert!(check_store_get(&l, all, "appStore", "m_mapApps").is_ok());
        assert!(check_store_get(&l, all, "appStore", "m_mapApps.size").is_ok());
        assert_eq!(code(check_store_get(&l, all, "appStore", "m_mapAppsX")), ErrorCode::Eperm, "prefix is segment-wise");
        assert_eq!(code(check_store_get(&l, all, "appStore", "other")), ErrorCode::Eperm);
        assert_eq!(code(check_store_get(&l, all, "appStore", "m_mapApps.m_strToken")), ErrorCode::Eperm);
        assert_eq!(code(check_store_get(&l, all, "appStore", "m_mapApps.constructor")), ErrorCode::Einval);
        assert_eq!(code(check_store_get(&l, all, "appStore", "m_mapApps.__proto__.x")), ErrorCode::Einval);
        assert_eq!(code(check_store_get(&l, all, "appStore", "a.b.c.d.e.f.g.h.i")), ErrorCode::Einval);
        assert_eq!(code(check_store_get(&l, all, "appStore", "a-b")), ErrorCode::Einval);
        assert_eq!(code(check_store_get(&l, all, "windowStore", "x")), ErrorCode::Einval);
        assert_eq!(code(check_store_get(&l, all, "friendStore", "x")), ErrorCode::Eperm);
        assert_eq!(code(check_store_get(&l, |p| p == Permission::SteamShim, "appStore", "m_mapApps")), ErrorCode::Eperm);
        let mut l2 = l.clone();
        l2.stores.get_mut("appStore").unwrap().insert(
            "m_mapApps.m_shortcutInfo".into(),
            Entry { reason: "x".into(), since: "1.1".into(), permission: Permission::SteamShortcutsRead },
        );
        let e = check_store_get(&l2, all, "appStore", "m_mapApps.m_shortcutInfo.exe").unwrap();
        assert_eq!(e.permission, Permission::SteamShortcutsRead, "most specific entry");
        assert_eq!(
            code(check_store_get(&l2, |p| p != Permission::SteamShortcutsRead, "appStore", "m_mapApps.m_shortcutInfo")),
            ErrorCode::Eperm
        );
        assert!(check_store_get(&l2, |p| p != Permission::SteamShortcutsRead, "appStore", "m_mapApps.size").is_ok());
    }

    #[test]
    fn names() {
        assert!(is_read_only_name("Apps.GetX") && is_read_only_name("Apps.BIsX") && is_read_only_name("Apps.BCanX"));
        for n in ["Apps.Getx", "Apps.Get", "Apps.SetX", "Apps.RegisterForX", "Apps", "Apps.isX"] {
            assert!(!is_read_only_name(n), "{n}");
        }
        assert_eq!(never_word("m_strAUTHSESSIONx"), Some("AuthSession"));
        assert_eq!(never_word("bLoggedIn"), None);
        assert_eq!(never_word("strLoginName"), Some("Login"));
        assert!(is_js_ident("$a_1") && !is_js_ident("1a") && !is_js_ident("") && !is_js_ident("a.b"));
        assert!(check_store_path_syntax("a.b.c.d.e.f.g.h").is_ok());
        assert!(check_store_path_syntax("a..b").is_err());
        assert!(check_store_path_syntax("prototype").is_err());
        assert_eq!(method_never("Updates.GetCurrentOSBranch"), Some(NeverReason::OsBranch));
        assert_eq!(method_never("Updates.CheckForUpdates"), Some(NeverReason::WriteIn("Updates")));
        assert_eq!(method_never("Apps.SetShortcutName"), Some(NeverReason::Prefix("Apps.SetShortcut")));
        assert_eq!(method_never("Apps.GetFriendAchievementsForApp"), None);
        assert_eq!(member_never("securitystore", "x"), Some(NeverReason::SecurityStore));
    }

    #[test]
    fn scrubbing() {
        let mut v = json!({"a": 1, "m_strAccountName": "x", "list": [{"Token": 1, "ok": true, "strLaunchOptions": "-x"}]});
        scrub_result(&mut v).unwrap();
        assert_eq!(v, json!({"a": 1, "list": [{"ok": true}]}));
        // Path segments and result keys are matched by the same rule.
        assert_eq!(key_never("strLaunchOptions"), Some(NeverReason::LaunchOptions));
        assert_eq!(member_never("appStore", "m_mapApps.strLaunchOptions"), Some(NeverReason::LaunchOptions));
        assert_eq!(key_never("m_strPersonaName"), None);
        let mut deep = json!(1);
        for _ in 0..8 {
            deep = json!([deep]);
        }
        assert!(scrub_result(&mut deep.clone()).is_ok());
        let mut deeper = json!([deep]);
        assert_eq!(scrub_result(&mut deeper).unwrap_err().code, ErrorCode::Einternal);
        let mut big = json!("x".repeat(MAX_RESULT_BYTES));
        assert_eq!(scrub_result(&mut big).unwrap_err().code, ErrorCode::Equota);
    }
}
