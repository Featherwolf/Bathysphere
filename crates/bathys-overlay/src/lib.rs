// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys-overlay`: Bathysphere's native renderer (egui) for the Home app (`--mode home`, a
//! non-Steam shortcut and the primary goal-1 L1 surface) and the gamescope overlay window
//! (`--mode overlay`), SPEC §8.3.
//!
//! | Module | What |
//! |---|---|
//! | [`client`] | hostd WebSocket over the unix socket (trusted `hello`), HTTP image fetches |
//! | [`app`] | state, hostd responses and pushes, the frame |
//! | [`screens`] | plugin list and page, store, updates, settings, hardware, health, tester |
//! | [`layers`] | modals, host dialogs, consent prompts, popups, viewer, toasts |
//! | [`tree`], [`richtext`] | drawing delivered UI trees (§6) |
//! | [`focus`], [`input`] | §6.6 navigation: spatial focus, buttons, repeat, legends |
//! | [`keytest`] | the tester's Key test screen: every key and button press and release |
//! | [`media`] | images through hostd only, decoded with bounds, LRU textures |
//! | [`window`] | overlay window atoms and root size (X11 through x11rb) |
//! | [`home`] | Home's shortcut appid, the running game, the on-screen keyboard |
//! | [`theme`], [`widgets`] | the large readable theme and focusable building blocks |

#![forbid(unsafe_code)]
// The fake hostd the navigation tests share with the Xvfb tests builds large `json!` values.
#![cfg_attr(test, recursion_limit = "512")]

pub mod app;
pub mod args;
pub mod client;
pub mod focus;
pub mod home;
pub mod input;
pub mod keytest;
pub mod layers;
pub mod media;
pub mod richtext;
pub mod screens;
pub mod theme;
pub mod tree;
pub mod widgets;
pub mod window;

/// This program's version (sent in `hello`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod nav_tests;
#[cfg(test)]
mod tests;
