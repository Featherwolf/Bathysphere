// SPDX-License-Identifier: GPL-2.0-or-later
//! The crate-wide error type.

use std::path::PathBuf;

use crate::cdp::CdpError;
use crate::vdf;

/// Errors from the L0 Steam functions. [`Error::code`] maps each one onto the broker error
/// codes of SPEC §5.2 so hostd can answer runtime calls directly.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// No Steam installation was found under the given home directory.
    #[error("no Steam installation found")]
    SteamNotFound,
    /// Steam is installed but no logged-in (or remembered) user was found.
    #[error("no Steam user found")]
    NoUser,
    /// A file could not be read or written.
    #[error("{op} {path}: {source}")]
    Io {
        /// What we were doing ("read", "write", "rename", ...).
        op: &'static str,
        /// The path involved.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// A text KeyValues file is malformed.
    #[error("{path}: {source}")]
    TextVdf {
        /// The file.
        path: PathBuf,
        /// The parse error.
        #[source]
        source: vdf::text::ParseError,
    },
    /// A binary KeyValues file is malformed.
    #[error("{path}: {source}")]
    BinaryVdf {
        /// The file.
        path: PathBuf,
        /// The parse error.
        #[source]
        source: vdf::binary::BinaryError,
    },
    /// A caller-supplied argument is invalid (bad artwork data, bad path, ...).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// The operation would touch something Bathysphere does not own (a shortcut or artwork file
    /// it did not create).
    #[error("not owned by Bathysphere: {0}")]
    NotOwned(String),
    /// Something needed on this device is missing (e.g. no `steam` or `xdg-open` to launch with).
    #[error("not supported on this device: {0}")]
    Unsupported(String),
    /// Starting a process failed.
    #[error("failed to start {program}: {source}")]
    Spawn {
        /// The program.
        program: String,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// A Chrome DevTools Protocol error.
    #[error(transparent)]
    Cdp(#[from] CdpError),
    /// Our own state file (ledger, flag record) is corrupt.
    #[error("corrupt state file {path}: {message}")]
    State {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        message: String,
    },
    /// A blocking task panicked or was cancelled.
    #[error("background task failed: {0}")]
    Task(String),
}

impl Error {
    pub(crate) fn io(op: &'static str, path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io { op, path: path.into(), source }
    }

    /// The SPEC §5.2 broker error code for this error: `ENOTSUP` (no Steam / no user / missing
    /// launcher), `EINVAL` (bad argument), `EPERM` (not ours), `ETIMEDOUT` (CDP timeout), otherwise
    /// `EINTERNAL`.
    pub fn code(&self) -> &'static str {
        match self {
            Error::SteamNotFound | Error::NoUser | Error::Unsupported(_) => "ENOTSUP",
            Error::InvalidArgument(_) => "EINVAL",
            Error::NotOwned(_) => "EPERM",
            Error::Cdp(CdpError::Timeout(_)) => "ETIMEDOUT",
            _ => "EINTERNAL",
        }
    }
}

/// Result alias for this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;
