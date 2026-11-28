// SPDX-License-Identifier: GPL-2.0-or-later
//! The store's error type, with stable codes and the §5.2 error code hostd reports.

use std::io;

use bathys_proto::ErrorCode;

use crate::package::PackageError;

/// Everything that can go wrong in the installed store, the catalog client and the admin tools.
///
/// Catalog errors are classified so hostd can tell the user something useful: [`Offline`] when
/// the catalog cannot be reached (nothing is wrong with it, try later), [`Expired`] when signed
/// metadata is out of date (a frozen mirror, or a wrong clock), [`Rollback`] when the catalog
/// offers older metadata than this device has already seen, [`Signature`] / [`Integrity`] when
/// something was tampered with.
///
/// [`Offline`]: StoreError::Offline
/// [`Expired`]: StoreError::Expired
/// [`Rollback`]: StoreError::Rollback
/// [`Signature`]: StoreError::Signature
/// [`Integrity`]: StoreError::Integrity
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// The catalog could not be reached (no network, DNS, refused connection, timeout).
    #[error("the catalog cannot be reached right now (offline?): {0}")]
    Offline(String),
    /// Signed metadata has expired: the catalog stopped updating (freeze attack or broken
    /// mirror) or the device clock is wrong.
    #[error("catalog metadata ({role}) has expired; the catalog may be stale or the clock wrong")]
    Expired {
        /// Which role.
        role: String,
    },
    /// The catalog offered metadata older than what this device has already seen.
    #[error("the catalog offered older metadata than this device has already seen ({0}); refusing (possible rollback attack)")]
    Rollback(String),
    /// A signature threshold was not met, or keys are wrong.
    #[error("catalog signature check failed: {0}")]
    Signature(String),
    /// A download does not match its signed length or hashes, or metadata disagrees with the
    /// snapshot (mix-and-match).
    #[error("download does not match the signed catalog: {0}")]
    Integrity(String),
    /// Signed metadata or a catalog index is malformed or inconsistent.
    #[error("catalog data is invalid: {0}")]
    Metadata(String),
    /// The system clock is earlier than a time this device already saw.
    #[error("the system clock went backwards ({0}); fix the clock and refresh again")]
    Clock(String),
    /// No verified catalog in this session yet (refresh first).
    #[error("the catalog has not been refreshed yet")]
    NotRefreshed,
    /// A plugin or version is not in the catalog.
    #[error("{0} is not in the catalog")]
    NotFound(String),
    /// The version exists but this install is outside its staged rollout.
    #[error("{id} {version} is not offered to this device yet (staged rollout)")]
    NotOffered {
        /// Plugin id.
        id: String,
        /// Version.
        version: String,
    },
    /// The version is revoked.
    #[error("{id} {version} has been revoked: {reason}")]
    Revoked {
        /// Plugin id.
        id: String,
        /// Version.
        version: String,
        /// Why.
        reason: String,
    },
    /// The version needs another host API.
    #[error("{id} {version} needs host API {api}, this host provides {host}")]
    Incompatible {
        /// Plugin id.
        id: String,
        /// Version.
        version: String,
        /// The version's `api` range.
        api: String,
        /// This host's API version.
        host: String,
    },
    /// The package was refused (§3.1, §3.2).
    #[error(transparent)]
    Package(#[from] PackageError),
    /// The package disagrees with its target custom metadata (§9.2).
    #[error("package does not match its catalog entry: {0}")]
    Mismatch(#[from] bathys_proto::store::StoreError),
    /// The plugin is not installed.
    #[error("{0} is not installed")]
    NotInstalled(String),
    /// Rollback without a previous version.
    #[error("{0} has no previous version to roll back to")]
    NoPrevious(String),
    /// The operation conflicts with the installed state (that version is already installed, or
    /// it is the current version).
    #[error("{0}")]
    Busy(String),
    /// Bad configuration (catalog URL, seed, root file).
    #[error("{0}")]
    Config(String),
    /// A file-system operation failed.
    #[error("{context}: {source}")]
    Io {
        /// What was being done.
        context: String,
        /// The error.
        source: io::Error,
    },
}

impl StoreError {
    /// Wrap an I/O error with what was being done.
    pub fn io(context: impl Into<String>, source: io::Error) -> StoreError {
        StoreError::Io {
            context: context.into(),
            source,
        }
    }

    /// A stable short code.
    pub fn code(&self) -> &'static str {
        match self {
            StoreError::Offline(_) => "offline",
            StoreError::Expired { .. } => "expired",
            StoreError::Rollback(_) => "rollback",
            StoreError::Signature(_) => "signature",
            StoreError::Integrity(_) => "integrity",
            StoreError::Metadata(_) => "metadata",
            StoreError::Clock(_) => "clock",
            StoreError::NotRefreshed => "not-refreshed",
            StoreError::NotFound(_) => "not-found",
            StoreError::NotOffered { .. } => "not-offered",
            StoreError::Revoked { .. } => "revoked",
            StoreError::Incompatible { .. } => "incompatible",
            StoreError::Package(_) => "package",
            StoreError::Mismatch(_) => "mismatch",
            StoreError::NotInstalled(_) => "not-installed",
            StoreError::NoPrevious(_) => "no-previous",
            StoreError::Busy(_) => "busy",
            StoreError::Config(_) => "config",
            StoreError::Io { .. } => "io",
        }
    }

    /// The §5.2 error code hostd answers with.
    pub fn error_code(&self) -> ErrorCode {
        match self {
            StoreError::Offline(_) => ErrorCode::Enet,
            StoreError::NotFound(_) | StoreError::NotInstalled(_) | StoreError::NoPrevious(_) => {
                ErrorCode::Enoent
            }
            StoreError::Revoked { .. } => ErrorCode::Eperm,
            StoreError::NotOffered { .. } | StoreError::Incompatible { .. } => ErrorCode::Enotsup,
            StoreError::Package(_) | StoreError::Mismatch(_) | StoreError::Config(_) => {
                ErrorCode::Einval
            }
            StoreError::NotRefreshed | StoreError::Busy(_) => ErrorCode::Ebusy,
            StoreError::Expired { .. }
            | StoreError::Rollback(_)
            | StoreError::Signature(_)
            | StoreError::Integrity(_)
            | StoreError::Metadata(_)
            | StoreError::Clock(_)
            | StoreError::Io { .. } => ErrorCode::Einternal,
        }
    }

    /// Is this "the catalog cannot be reached" (worth retrying later, nothing is wrong)?
    pub fn is_offline(&self) -> bool {
        matches!(self, StoreError::Offline(_))
    }

    /// Does this error suggest tampering (rollback, freeze, signatures, hashes)?
    pub fn is_security(&self) -> bool {
        matches!(
            self,
            StoreError::Expired { .. }
                | StoreError::Rollback(_)
                | StoreError::Signature(_)
                | StoreError::Integrity(_)
                | StoreError::Mismatch(_)
        )
    }
}

/// Result with [`StoreError`].
pub type Result<T, E = StoreError> = std::result::Result<T, E>;
