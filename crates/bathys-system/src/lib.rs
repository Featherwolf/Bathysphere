// SPDX-License-Identifier: GPL-2.0-or-later
//! Hardware, system information and gamescope integration for Bathysphere's L0/L1 layers.
//!
//! This crate is the only part of Bathysphere that talks to the device below Steam
//! (SPEC §0, §3.3 `system.*` and `display.looks`, §8.3, §8.4). Every device-only piece sits
//! behind a trait with a real implementation and an in-memory fake, so `bathys-hostd` and
//! its tests run anywhere:
//!
//! | Module | What | Trait | Real | Fake |
//! |---|---|---|---|---|
//! | [`steamos_manager`] | TDP, GPU level/clock/power profile, performance profile, CPU boost, governor, fan control, charge limit, relayed remotes | [`steamos_manager::HardwareControl`] | [`steamos_manager::SteamOsManager`] (session bus) | [`steamos_manager::FakeHardware`] |
//! | [`power_profiles`] | coarse energy mode through power-profiles-daemon / tuned-ppd holds | [`power_profiles::EnergyControl`] | [`power_profiles::PowerProfiles`] (system bus) | [`power_profiles::FakePowerProfiles`], [`bus_fakes::ppd`] |
//! | [`hw1`] | the Hw1 provider (boost, EPP, CPU limits, SoC balance, GPU range, fan, charge behaviour, package power), checked against `schemas/hw1.xml` | [`hw1::Hw1Control`] | [`hw1::Hw1Client`] (system bus) | [`hw1::FakeHw1`], [`bus_fakes::hw1`] |
//! | [`logind`] | seat0 active session, display session, `PrepareForSleep` (read only) | – | [`logind::Logind`] (system bus) | [`bus_fakes::logind`] |
//! | [`hw_bounds`] | hostd's own DMI-keyed bounds table (SPEC §11.3) | – | compiled | – |
//! | [`health`] | the hardware part of `health` from all of the above | – | [`health::hardware_health`] | the fakes above |
//! | [`sysinfo`] | vendor/product, os-release, kernel, battery, SteamOS/Bazzite | – | [`sysinfo::SysInfo::new`] | [`sysinfo::SysInfo::with_root`] (fixture tree) |
//! | [`gamescope::looks`] | 3D-LUT looks | [`gamescope::looks::LookControl`] | [`gamescope::looks::GamescopeLooks`] | [`gamescope::looks::FakeLooks`] |
//! | [`gamescope::action_binding`] | overlay chord via `gamescope_action_binding` | – | [`gamescope::action_binding::ActionBindingClient`] | protocol mock in `tests/wayland_mock.rs` |
//! | [`gamescope::x11`] | overlay window atoms, gamescope root atoms | – | [`gamescope::x11::GamescopeX11`] | Xvfb in tests |
//! | [`inputplumber`] | InputPlumber intercept mode | [`inputplumber::InputIntercept`] | [`inputplumber::InputPlumber`] (system bus) | [`inputplumber::FakeInputPlumber`] |
//!
//! Errors carry their SPEC §5.2 code ([`Error::code`]: `ENOTSUP`, `EINVAL`, `EPERM`,
//! `ETIMEDOUT`, `EBUSY`, `ERATE`, `EINTERNAL`), so hostd can forward them as broker
//! results. Result types serialize to the exact §5.3 JSON shapes. Nothing here needs or
//! uses root: hardware changes go only through the §11 backends (steamos-manager's public
//! session-bus API, as Steam does; power-profiles-daemon holds; the non-root Hw1 provider),
//! and logind is only read. Nothing here writes sysfs.
//!
//! All async APIs run on tokio (any flavour). The X11 helpers are synchronous; each call is
//! one or two local round trips.
//!
//! ```no_run
//! # async fn demo() -> bathys_system::Result<()> {
//! use std::sync::Arc;
//! use bathys_system::steamos_manager::{FakeHardware, HardwareControl, SteamOsManager};
//!
//! // Real hardware when steamos-manager is there, the fake otherwise (developer mode).
//! let hw: Arc<dyn HardwareControl> = match SteamOsManager::connect().await {
//!     Ok(sm) if sm.probe().await?.service_present => Arc::new(sm),
//!     _ => Arc::new(FakeHardware::steam_deck()),
//! };
//! let tdp = hw.tdp().await?;                   // {watts, min, max} or ENOTSUP
//! let err = hw.set_tdp(tdp.max + 1).await;     // EINVAL, nothing sent
//! assert_eq!(err.unwrap_err().code(), "EINVAL");
//! # Ok(()) }
//! ```

#![warn(missing_docs)]

pub mod bluez;
pub mod bus_fakes;
mod dbus_util;
pub mod error;
mod fs_util;
pub mod gamescope;
pub mod health;
pub mod hw1;
pub mod hw_bounds;
pub mod inputplumber;
pub mod logind;
pub mod power_profiles;
pub mod steamos_manager;
pub mod sysinfo;

pub use error::{Error, Result};
