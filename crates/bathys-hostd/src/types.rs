// SPDX-License-Identifier: GPL-2.0-or-later
//! Shared internal types (architect-owned; see ARCHITECTURE.md "Shared types").
//!
//! Everything here is used by more than one module. Module engineers do not change these types
//! during the parallel phase; ask the integrator for additions. Wire types come from
//! `bathys_proto` and are re-exported, never redefined.
//!
//! Error mapping: every fallible operation that can reach a plugin or an API client returns
//! [`RpcResult`], whose error is the proto [`RpcError`] (a §5.2 [`ErrorCode`] plus a message).
//! [`IntoRpc`] converts the error types of the crates hostd links (I/O, bathys-steam,
//! bathys-system, bathys-sandbox, settings) onto those codes in one place, so modules never
//! invent their own mapping. Messages must never contain broker params, results or secrets
//! (§4); [`IntoRpc`] messages only carry the source error's own text.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub use bathys_proto::api::{ClientClass, ClientKind, PackageSource, PluginState};
pub use bathys_proto::layers::{Layer, LayerFlags, LayerSet};
pub use bathys_proto::manifest::{Manifest, Permission, PluginId, Surface, SurfaceKind};
pub use bathys_proto::rpc::{AppCtx, AppId, ErrorCode, FocusCtx, RenderCtx, RpcError};

/// Result of anything that answers a plugin call or an API op.
pub type RpcResult<T> = Result<T, RpcError>;

/// Build an [`RpcError`].
pub fn rpc_err(code: ErrorCode, message: impl Into<String>) -> RpcError {
    RpcError::new(code, message)
}

/// `ENOTSUP` (§5.2: not available on this device): the backing interface or layer is absent or
/// unhealthy here. `what` names the method, op or interface.
pub fn not_supported(what: &str) -> RpcError {
    RpcError::new(ErrorCode::Enotsup, format!("`{what}` is not available on this device"))
}

/// `EINTERNAL` with a message (a host bug or an unexpected local failure).
pub fn internal(message: impl Into<String>) -> RpcError {
    RpcError::new(ErrorCode::Einternal, message)
}

// ---------------------------------------------------------------------------------------------
// Error mapping
// ---------------------------------------------------------------------------------------------

/// Map a library error onto the §5.2 codes. Implemented for the error types hostd links.
pub trait IntoRpc {
    /// The protocol error for `self`.
    fn into_rpc(self) -> RpcError;
}

impl IntoRpc for RpcError {
    fn into_rpc(self) -> RpcError {
        self
    }
}

/// I/O errors: not found → `ENOENT`, permission denied → `EPERM`, a full disk or quota →
/// `EQUOTA`, timeouts → `ETIMEDOUT`, anything else → `EINTERNAL`. Callers that know better
/// (a missing *backend* is `ENOTSUP`, not `ENOENT`) map before calling this.
impl IntoRpc for std::io::Error {
    fn into_rpc(self) -> RpcError {
        use std::io::ErrorKind as K;
        let code = match self.kind() {
            K::NotFound => ErrorCode::Enoent,
            K::PermissionDenied => ErrorCode::Eperm,
            K::StorageFull | K::QuotaExceeded | K::FileTooLarge => ErrorCode::Equota,
            K::TimedOut => ErrorCode::Etimedout,
            K::InvalidInput => ErrorCode::Einval,
            _ => ErrorCode::Einternal,
        };
        RpcError::new(code, self.to_string())
    }
}

/// bathys-steam errors carry their own §5.2 code ([`bathys_steam::Error::code`]).
impl IntoRpc for bathys_steam::Error {
    fn into_rpc(self) -> RpcError {
        let code = ErrorCode::from_name(self.code()).unwrap_or(ErrorCode::Einternal);
        RpcError::new(code, self.to_string())
    }
}

/// bathys-system errors carry their own §5.2 code ([`bathys_system::Error::code`]).
impl IntoRpc for bathys_system::Error {
    fn into_rpc(self) -> RpcError {
        let code = ErrorCode::from_name(self.code()).unwrap_or(ErrorCode::Einternal);
        RpcError::new(code, self.to_string())
    }
}

/// A refused `settings.set` is `EINVAL` (§8.2).
impl IntoRpc for bathys_proto::api::SettingsError {
    fn into_rpc(self) -> RpcError {
        self.to_rpc()
    }
}

/// A sandbox that cannot be started fails closed: `ENOTSUP` when no isolation is available on
/// this device, `EINTERNAL` otherwise (the launch failed; the supervisor counts it as a crash).
impl IntoRpc for bathys_sandbox::SpawnError {
    fn into_rpc(self) -> RpcError {
        let code = match self {
            bathys_sandbox::SpawnError::FailClosed(_) => ErrorCode::Enotsup,
            _ => ErrorCode::Einternal,
        };
        RpcError::new(code, self.to_string())
    }
}

/// `result.map_err(IntoRpc::into_rpc)` as a method.
pub trait RpcResultExt<T> {
    /// Map the error with [`IntoRpc`].
    fn rpc(self) -> RpcResult<T>;
}

impl<T, E: IntoRpc> RpcResultExt<T> for Result<T, E> {
    fn rpc(self) -> RpcResult<T> {
        self.map_err(IntoRpc::into_rpc)
    }
}

// ---------------------------------------------------------------------------------------------
// Connections
// ---------------------------------------------------------------------------------------------

/// One connection that can receive pushes: an API client (unix socket or TCP WebSocket) or one
/// shim injection acting as the L3 renderer (§7.1). Ids are never reused within a hostd run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ConnId(pub u64);

impl fmt::Display for ConnId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "conn#{}", self.0)
    }
}

/// How a connection reached hostd (§8.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Endpoint {
    /// `hostd.sock`; the peer credentials were read at accept.
    Unix {
        /// Peer uid (equal to hostd's uid, else the connection was refused).
        uid: u32,
        /// Peer pid, when the kernel reported one.
        pid: Option<i32>,
    },
    /// TCP `127.0.0.1:33771` with the token (the web UI on the device; no cookie, §8.1).
    Loopback,
    /// The LAN port `0.0.0.0:33772` (HTTPS, §8.5).
    Lan {
        /// The paired device, `None` before pairing.
        device_id: Option<String>,
    },
    /// One injection of the shim into `SharedJSContext` (the L3 renderer, §7.1, §7.3).
    Shim {
        /// Injection counter (a new binding name and nonce each time).
        injection: u64,
    },
    /// One injection of `shim-store.js` into a game's store page (§7.4).
    StorePage {
        /// Injection counter.
        injection: u64,
    },
}

/// Which renderer draws on a connection (dialogs, openUrl wording and delivered-tree form
/// depend on it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Renderer {
    /// Home (`bathys-overlay --mode home`).
    Home,
    /// The overlay (`bathys-overlay --mode overlay`).
    Overlay,
    /// The web UI (local or a paired phone).
    Web,
    /// shim-l3 inside Steam.
    ShimL3,
    /// `shim-store.js` in a game's store page (§7.4): §6 trees, links open in Steam's browser.
    StorePage,
}

/// What hostd knows about one connection ([`crate::clients::ClientHub`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientInfo {
    /// Its id.
    pub conn: ConnId,
    /// Transport and peer.
    pub endpoint: Endpoint,
    /// Access class for §8.2 op checks; `None` for the shim (it uses no §8.2 ops).
    pub class: Option<ClientClass>,
    /// `hello.client`, once the client said hello.
    pub kind: Option<ClientKind>,
    /// `hello.homeAppid` (Home only, trusted only).
    pub home_appid: Option<AppId>,
}

impl ClientInfo {
    /// Trusted local client (Home, overlay or CLI on the unix socket with matching uid, §8.1).
    pub fn is_trusted(&self) -> bool {
        self.class == Some(ClientClass::Trusted)
    }

    /// The renderer on this connection, if it draws UI trees.
    pub fn renderer(&self) -> Option<Renderer> {
        match self.endpoint {
            Endpoint::Shim { .. } => return Some(Renderer::ShimL3),
            Endpoint::StorePage { .. } => return Some(Renderer::StorePage),
            _ => {}
        }
        // Home and the overlay are host windows only on the unix socket (trusted, §8.1): a TCP
        // or LAN client that names one of them in `hello` still draws as the web UI, so it
        // never gets what only host windows get (the openUrl sheet handing the URL to Steam,
        // remembered approvals, hardware confirms).
        match self.kind? {
            ClientKind::Home if self.is_trusted() => Some(Renderer::Home),
            ClientKind::Overlay if self.is_trusted() => Some(Renderer::Overlay),
            ClientKind::Home | ClientKind::Overlay | ClientKind::Web => Some(Renderer::Web),
            ClientKind::Cli => None,
        }
    }

    /// Home or the overlay (hardware confirms, remembered openUrl approvals, §4, §5.3).
    pub fn is_home_or_overlay(&self) -> bool {
        self.is_trusted() && matches!(self.renderer(), Some(Renderer::Home | Renderer::Overlay))
    }

    /// The shim (L3 renderer).
    pub fn is_shim(&self) -> bool {
        matches!(self.endpoint, Endpoint::Shim { .. })
    }
}

// ---------------------------------------------------------------------------------------------
// Plugins and surfaces
// ---------------------------------------------------------------------------------------------

/// Everything the supervisor and the broker need to know about an installed, enabled plugin.
/// Built by the registry ([`crate::registry::Registry::runnable`]); immutable for one sandbox
/// run (a grant or version change stops the sandbox and builds a new one).
#[derive(Debug, Clone, PartialEq)]
pub struct PluginCtx {
    /// Plugin id.
    pub id: PluginId,
    /// The validated manifest of the current version.
    pub manifest: Arc<Manifest>,
    /// Granted permissions (always a subset of `manifest.permissions`).
    pub granted: Arc<[Permission]>,
    /// The layers the manifest declares (§3.3), fixed per version.
    pub declared: LayerSet,
    /// The extracted, read-only version directory (`data/plugins/<id>/<version>/`).
    pub package_dir: PathBuf,
    /// Where it was installed from.
    pub source: PackageSource,
}

impl PluginCtx {
    /// Build from a manifest, intersecting `granted` with what the manifest requests (a grant
    /// for a permission the manifest no longer requests is never honoured: fail closed).
    pub fn new(
        manifest: Arc<Manifest>,
        granted: &[Permission],
        package_dir: PathBuf,
        source: PackageSource,
    ) -> PluginCtx {
        let granted: Vec<Permission> = manifest.permissions.iter().copied().filter(|p| granted.contains(p)).collect();
        PluginCtx {
            id: manifest.id.clone(),
            declared: manifest.declared_layers(),
            granted: granted.into(),
            manifest,
            package_dir,
            source,
        }
    }

    /// Is `p` granted?
    pub fn has(&self, p: Permission) -> bool {
        self.granted.contains(&p)
    }

    /// Display name.
    pub fn name(&self) -> &str {
        &self.manifest.name
    }

    /// Version.
    pub fn version(&self) -> &semver::Version {
        &self.manifest.version
    }
}

/// One sandbox run of a plugin. `inst` numbers and timers are unique per run (§5.2); a value
/// from an earlier run is stale.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RunId(pub u64);

/// The context of one broker call (§5.3), built by the supervisor for each runtime `call`.
#[derive(Debug, Clone)]
pub struct CallCtx {
    /// The calling plugin.
    pub plugin: Arc<PluginCtx>,
    /// Its current sandbox run.
    pub run: RunId,
    /// The runtime's `call.id` (for correlation in debug logs only).
    pub call_id: u64,
}

/// Names one surface instance or modal, as ops and runtime messages carry it: `inst` is present
/// exactly when `surface` is not `modal` (then `id` is the modal id, `m:<n>`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SurfaceRef {
    /// Plugin.
    pub plugin: PluginId,
    /// Surface (or `modal`).
    pub surface: Surface,
    /// Contribution id, or the modal id.
    pub id: String,
    /// Surface instance (`None` exactly for modals).
    pub inst: Option<u64>,
}

/// The key of a surface instance (§5.2): one instance per (plugin, surface, id) for panels and
/// Quick Access tabs, and per (plugin, surface, id, `ctx.appid`) for game-page sections.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SurfaceKey {
    /// Plugin.
    pub plugin: PluginId,
    /// Declared surface kind.
    pub surface: SurfaceKind,
    /// Contribution id.
    pub id: String,
    /// The app of a game-page section (`None` for the other kinds).
    pub appid: Option<AppId>,
    /// `format: "elements"` (§5.2: a separate instance for each format).
    pub elements: bool,
}

/// What the supervisor reports about a plugin's sandbox for `plugins.list` (§8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeStatus {
    /// `running`, `stopped`, `crashed` or `suspended` (`revoked` is the registry's).
    pub state: PluginState,
    /// Replies dropped because their invoke was no longer pending (§5.2).
    pub late_replies: u64,
}

impl Default for RuntimeStatus {
    fn default() -> Self {
        RuntimeStatus { state: PluginState::Stopped, late_replies: 0 }
    }
}

/// Why a plugin stops being active ([`crate::events::Event::PluginDeactivated`]); hardware
/// leases end for every reason (§4 "Hardware leases").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeactivateReason {
    /// `plugin.disable`.
    Disabled,
    /// `plugin.uninstall`.
    Uninstalled,
    /// The installed version was revoked (§4 "Revocation").
    Revoked,
    /// 5 crashes in 10 minutes (§4).
    CrashSuspended,
    /// A new version replaced the running one (update or rollback).
    Replaced,
    /// A permission was withdrawn.
    PermissionLost,
    /// Safe mode (§4).
    SafeMode,
    /// hostd is shutting down.
    Shutdown,
}

/// The user-facing locale pair sent in `init` (§5.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locale {
    /// BCP 47 tag (`pt-BR`); `en` when nothing better is known.
    pub bcp47: String,
    /// Steam's own language name from `registry.vdf`, when known.
    pub steam_language: Option<String>,
}

impl Default for Locale {
    fn default() -> Self {
        Locale { bcp47: "en".into(), steam_language: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(perms: &str) -> Manifest {
        let json = format!(
            r#"{{"manifestVersion":1,"id":"io.example.types.test","name":"T","version":"1.0.0","description":"d",
                "api":"^1.1","permissions":{perms}}}"#
        );
        Manifest::parse(&json).expect("manifest")
    }

    #[test]
    fn plugin_ctx_intersects_grants_with_requested() {
        let m = Arc::new(manifest(r#"["storage","notifications"]"#));
        let ctx = PluginCtx::new(
            m,
            &[Permission::Storage, Permission::Network, Permission::Secrets],
            PathBuf::from("/x"),
            PackageSource::File,
        );
        assert!(ctx.has(Permission::Storage));
        assert!(!ctx.has(Permission::Network), "not requested by the manifest");
        assert!(!ctx.has(Permission::Notifications), "requested but not granted");
        assert_eq!(ctx.granted.len(), 1);
    }

    #[test]
    fn io_errors_map_to_spec_codes() {
        use std::io::{Error, ErrorKind};
        assert_eq!(Error::from(ErrorKind::NotFound).into_rpc().code, ErrorCode::Enoent);
        assert_eq!(Error::from(ErrorKind::PermissionDenied).into_rpc().code, ErrorCode::Eperm);
        assert_eq!(Error::from(ErrorKind::StorageFull).into_rpc().code, ErrorCode::Equota);
        assert_eq!(Error::from(ErrorKind::TimedOut).into_rpc().code, ErrorCode::Etimedout);
        assert_eq!(Error::from(ErrorKind::BrokenPipe).into_rpc().code, ErrorCode::Einternal);
    }

    #[test]
    fn renderer_classification() {
        let mut c = ClientInfo {
            conn: ConnId(1),
            endpoint: Endpoint::Unix { uid: 1000, pid: None },
            class: Some(ClientClass::Trusted),
            kind: Some(ClientKind::Home),
            home_appid: None,
        };
        assert_eq!(c.renderer(), Some(Renderer::Home));
        assert!(c.is_home_or_overlay());
        c.kind = Some(ClientKind::Cli);
        assert_eq!(c.renderer(), None);
        c.kind = Some(ClientKind::Web);
        c.class = Some(ClientClass::Local);
        assert!(!c.is_home_or_overlay());
        // A web or LAN client naming Home or the overlay in `hello` draws as the web UI.
        for (kind, class, endpoint) in [
            (ClientKind::Home, ClientClass::Local, Endpoint::Loopback),
            (ClientKind::Overlay, ClientClass::Local, Endpoint::Loopback),
            (ClientKind::Home, ClientClass::Remote, Endpoint::Lan { device_id: Some("d".into()) }),
        ] {
            let spoof = ClientInfo { kind: Some(kind), class: Some(class), endpoint, ..c.clone() };
            assert_eq!(spoof.renderer(), Some(Renderer::Web), "{kind:?} over {class:?}");
            assert!(!spoof.is_home_or_overlay());
        }
        let s = ClientInfo { endpoint: Endpoint::Shim { injection: 3 }, class: None, kind: None, ..c };
        assert_eq!(s.renderer(), Some(Renderer::ShimL3));
        assert!(!s.is_trusted());
    }
}
