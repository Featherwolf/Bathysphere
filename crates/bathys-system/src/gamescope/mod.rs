// SPDX-License-Identifier: GPL-2.0-or-later
//! gamescope integration (SPEC §0 L0/L1, §8.3, §8.4).
//!
//! | Module | What |
//! |---|---|
//! | [`session`] | find the session: `GAMESCOPE_WAYLAND_DISPLAY`, `DISPLAY`, SteamOS's `gamescope-environment` file |
//! | [`x11`] | overlay window atoms (`STEAM_OVERLAY`, `STEAM_INPUT_FOCUS`, `GAMESCOPE_EXTERNAL_OVERLAY`) and gamescope's root atoms (focused app, ...) |
//! | [`action_binding`] | global key bindings via `gamescope_action_binding` (the overlay chord) |
//! | [`keysym`] | keysyms, modifiers, trigger encoding |
//! | [`version`] | the version tables: `no_block` semantics per gamescope version, look mechanisms |
//! | [`looks`] | 3D-LUT looks via `gamescope_control` or the look atoms |
//! | [`wayland`] | probing gamescope's private Wayland globals |
//! | [`protocol`] | wayland-scanner output for the copied protocol XMLs |
//!
//! [`probe`] collects everything hostd needs for `health.gamescope`.

pub mod action_binding;
pub mod keysym;
pub mod looks;
pub mod protocol;
pub mod session;
pub mod version;
pub mod wayland;
pub mod x11;

use std::path::Path;

use serde::{Deserialize, Serialize};

use self::looks::{GamescopeLooks, LookControl, LookMethod, LookSupport};
use self::session::GamescopeSession;
use self::version::{
    hotkey_issues, no_block_decision, GamescopeVersion, HotkeyIssue, NoBlockDecision,
};
use self::wayland::{probe_wayland, WaylandProbe, DEFAULT_TIMEOUT};
use self::x11::{with_x11, RootState};

/// Everything known about the running gamescope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GamescopeProbe {
    /// The detected session, if any.
    pub session: Option<GamescopeSession>,
    /// Private Wayland globals (`None` if the socket could not be probed).
    pub wayland: Option<WaylandProbe>,
    /// Root-window state of the X display (`None` if unknown or unreachable).
    pub root: Option<RootState>,
    /// `gamescope --version`, if it could be run and parsed.
    pub version: Option<GamescopeVersion>,
    /// `no_block` semantics to use for action bindings.
    pub no_block: NoBlockDecision,
    /// Known gamescope bugs that may make bindings miss triggers on this build (see
    /// [`version::hotkey_issues`]); empty on SteamOS 3.9 and newer.
    pub hotkey_issues: Vec<HotkeyIssue>,
    /// Look support.
    pub looks: LookSupport,
}

impl GamescopeProbe {
    /// A gamescope session is running (its Wayland socket answered, or its X root has
    /// gamescope's markers).
    pub fn present(&self) -> bool {
        self.wayland.is_some() || self.root.as_ref().is_some_and(RootState::is_gamescope)
    }

    /// `gamescope_action_binding_manager` is offered (SPEC §8.2 `health.gamescope.actionBinding`).
    pub fn action_binding(&self) -> bool {
        self.wayland
            .as_ref()
            .is_some_and(|w| w.action_binding.is_some())
    }
}

/// Probe `session` (detected with [`GamescopeSession::detect`] when `None`). Runs
/// `gamescope_binary --version` when given (normally `Path::new("gamescope")`), connects to
/// the Wayland socket once and to the X display once. Never fails: unreachable parts are
/// `None`. Each step is bounded (3 s for `--version`, [`DEFAULT_TIMEOUT`] for the Wayland
/// and X11 exchanges), so a hung gamescope or Xwayland cannot stall the caller. Changes
/// nothing in the session.
pub async fn probe(
    session: Option<GamescopeSession>,
    gamescope_binary: Option<&Path>,
) -> GamescopeProbe {
    let session = session.or_else(GamescopeSession::detect);
    let version = match gamescope_binary {
        Some(bin) if session.is_some() => version::detect_version(bin).await.ok().flatten(),
        _ => None,
    };
    let wayland = match session.as_ref().and_then(GamescopeSession::wayland_socket) {
        Some(sock) => probe_wayland(&sock, DEFAULT_TIMEOUT).await.ok(),
        None => None,
    };
    let root = match session.as_ref().and_then(|s| s.x_display.clone()) {
        Some(display) => with_x11(Some(display), DEFAULT_TIMEOUT, |x| x.root_state())
            .await
            .ok(),
        None => None,
    };
    let control_version = wayland.as_ref().and_then(|w| w.control);
    let no_block = no_block_decision(version, control_version);
    let hotkey_issues = if wayland.as_ref().is_some_and(|w| w.action_binding.is_some()) {
        hotkey_issues(version, control_version)
    } else {
        Vec::new()
    };
    let control = wayland
        .as_ref()
        .is_some_and(WaylandProbe::supports_control_looks);
    let root_atom = root.as_ref().is_some_and(RootState::is_gamescope);
    let preferred = if control {
        Some(LookMethod::ControlProtocol)
    } else if root_atom {
        Some(LookMethod::RootAtom)
    } else {
        None
    };
    GamescopeProbe {
        session,
        wayland,
        root,
        version,
        no_block,
        hotkey_issues,
        looks: LookSupport {
            control,
            root_atom,
            preferred,
        },
    }
}

/// Convenience: a [`LookControl`] for the detected session, or `None` outside gamescope.
pub fn looks_for_detected_session() -> Option<Box<dyn LookControl>> {
    GamescopeSession::detect().map(|s| Box::new(GamescopeLooks::new(s)) as Box<dyn LookControl>)
}
