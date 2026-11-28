// SPDX-License-Identifier: GPL-2.0-or-later
//! Bathysphere store (§3.1, §4, §9).
//!
//! * [`package`]: the `.bpk` format. A strict reader that refuses every archive construct tar and
//!   gzip implementations read differently (so `tools/review` and the store always see the same
//!   files), the §3.1 extraction rules, manifest and package-path validation through bathys-proto,
//!   read-only extraction, and the deterministic writer `bathys-plugin pack` uses.
//!
//! The rest needs the default `client` feature:
//!
//! * `installed`: the on-disk store of installed plugins (`data/plugins/<id>/<version>/`, the
//!   `current` symlink, the previous version kept for rollback, uninstall with or without purge),
//!   with crash-safe operations. Which plugins are enabled is hostd's (`state.json`).
//! * `client`: the TUF catalog client (tough): pinned root, `state/tuf/` datastore, refresh with
//!   rollback and freeze protection, verified downloads, catalog, revocations, target custom
//!   metadata checks, staged rollout and provider refusals.
//! * `backend`: the `StoreBackend` trait hostd uses, implemented by `Store`.
//! * `admin`: the catalog repository tooling behind `bathys-catalog`.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

pub mod package;

pub use package::{Archive, Package, PackageError};

#[cfg(feature = "client")]
pub mod error;
#[cfg(feature = "client")]
pub mod fsutil;
#[cfg(feature = "client")]
pub mod installed;

#[cfg(feature = "client")]
pub use error::{Result, StoreError};
#[cfg(feature = "client")]
pub use installed::{InstalledPlugin, InstalledStore, InstalledVersion};
#[cfg(feature = "client")]
pub mod backend;
#[cfg(feature = "client")]
pub mod client;
pub mod revocation;

#[cfg(feature = "client")]
pub use backend::{InstallSource, Store, StoreBackend};
#[cfg(feature = "client")]
pub use client::{CatalogClient, ClientConfig, Offer, VerifiedPackage};
#[cfg(feature = "client")]
pub mod admin;
