// SPDX-License-Identifier: GPL-2.0-or-later
//! Bathysphere's Steam integration.
//!
//! **L0** (SPEC §0): Steam's on-disk data and `steam://` URLs, no debug port needed.
//! - [`paths`]: find Steam roots (native `~/.steam/steam`, `~/.steam/root`, `~/.local/share/Steam`;
//!   Flatpak `~/.var/app/com.valvesoftware.Steam/data/Steam`).
//! - [`vdf`]: KeyValues text and binary formats.
//! - [`library`]: installed apps, library folders, playtime (`steam.apps.list/details`).
//! - [`users`]: `loginusers.vdf`, current user (`steam.user.current`).
//! - [`shortcuts`]: non-Steam shortcuts; create/update/remove only Bathysphere's own (Home app).
//! - [`artwork`]: custom grid/hero/logo/icon/wide artwork with a ledger and backups
//!   (`steam.artwork.set/reset`).
//! - [`running`]: the running game from `/proc` (`steam.apps.current`).
//! - [`launch`]: `steam://rungameid/` (`steam.apps.launch`).
//!
//! **L2/L3 plumbing**: [`cdp`] — the debug flag file, the DevTools target list, an async CDP
//! client and the [`cdp::Injector`] that keeps the shim injected into `SharedJSContext`.
//!
//! [`Steam`] bundles the L0 parts behind async methods for hostd:
//!
//! ```no_run
//! # async fn demo() -> Result<(), bathys_steam::Error> {
//! use bathys_steam::{AppListOptions, Steam, SteamConfig};
//! let steam = Steam::new(SteamConfig::new("/home/deck", "/home/deck/.local/state/bathysphere"));
//! let apps = steam.apps_list(AppListOptions { installed_only: true, ..Default::default() }).await?;
//! let user = steam.current_user().await?;
//! # let _ = (apps, user); Ok(()) }
//! ```
//!
//! Every function takes explicit paths (home, root, proc root, state dir) so tests run against
//! temp directories; device-only behaviour sits behind traits with fakes
//! ([`launch::CommandRunner`] / [`launch::RecordingRunner`], [`running::ProcScanner`] over any proc
//! root, the CDP client against any DevTools endpoint).

#![warn(missing_docs)]

pub mod artwork;
pub mod cdp;
mod error;
mod fsutil;
pub mod launch;
pub mod library;
pub mod paths;
pub mod running;
pub mod shortcuts;
mod steam;
pub mod users;
pub mod vdf;

pub use artwork::{ArtworkKind, ArtworkStore};
pub use error::{Error, Result};
pub use library::{AppDetails, AppSummary, InstalledApp};
pub use paths::{InstallKind, SteamRoot};
pub use shortcuts::{Shortcut, ShortcutSpec, ShortcutWrite};
pub use steam::{AppListOptions, ArtworkWrite, CurrentApp, Steam, SteamConfig};
pub use users::{CurrentUser, LoginUser};
