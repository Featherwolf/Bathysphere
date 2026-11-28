// SPDX-License-Identifier: GPL-2.0-or-later
//! The overlay window's X11 side (SPEC §8.3): gamescope's Xwayland is an X server, so the
//! overlay is an ordinary X11 window (created by winit) whose properties gamescope reads.
//!
//! While shown the window is full root width and carries `STEAM_OVERLAY=1` and
//! `STEAM_INPUT_FOCUS=1`, which satisfies gamescope's rule for the interactive overlay ("width ≥
//! root width or STEAM_INPUT_FOCUS", 3.16.30.2, 3.16.31, 3.17.0). Hidden, `STEAM_INPUT_FOCUS` is
//! `0` and the window is unmapped (at opacity 0 and full width it could still win gamescope's
//! overlay pick). `GAMESCOPE_EXTERNAL_OVERLAY` replaces `STEAM_OVERLAY` only when the device
//! probe says so (`--overlay-slot external`); that slot is display-only.
//!
//! Property writes go through bathys-system's x11rb helpers on a connection of our own; mapping
//! and unmapping stay with winit (`ViewportCommand::Visible`) so its state stays right.

use bathys_system::gamescope::x11::{GamescopeX11, InputFocus};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::ConnectionExt as _;

/// Which gamescope slot the overlay uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Slot {
    /// `STEAM_OVERLAY` (interactive). The default.
    #[default]
    Steam,
    /// `GAMESCOPE_EXTERNAL_OVERLAY` (display-only fallback chosen by the device probe).
    External,
}

/// The root window size of `display` (`None`: `$DISPLAY`), in pixels.
pub fn root_size(display: Option<&str>) -> Option<(u16, u16)> {
    let x = GamescopeX11::connect(display).ok()?;
    geometry(&x)
}

fn geometry(x: &GamescopeX11) -> Option<(u16, u16)> {
    let g = x.connection().get_geometry(x.root()).ok()?.reply().ok()?;
    Some((g.width, g.height))
}

/// The X11 id of a raw window handle (winit gives Xlib or XCB handles on X11).
pub fn x11_window_id(h: raw_window_handle::RawWindowHandle) -> Option<u32> {
    match h {
        raw_window_handle::RawWindowHandle::Xlib(x) => u32::try_from(x.window).ok(),
        raw_window_handle::RawWindowHandle::Xcb(x) => Some(x.window.get()),
        _ => None,
    }
}

/// Property control of the overlay window.
pub struct OverlayWindow {
    x: GamescopeX11,
    window: u32,
    slot: Slot,
}

impl std::fmt::Debug for OverlayWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OverlayWindow").field("window", &self.window).field("slot", &self.slot).finish()
    }
}

impl OverlayWindow {
    /// Connect to `$DISPLAY` and mark `window` as the overlay (its slot atom set, input focus 0).
    pub fn new(window: u32, slot: Slot) -> Result<OverlayWindow, String> {
        let x = GamescopeX11::connect(None).map_err(|e| e.to_string())?;
        let w = OverlayWindow { x, window, slot };
        match slot {
            Slot::Steam => w.x.set_steam_overlay(window, true).map_err(|e| e.to_string())?,
            Slot::External => w.x.set_external_overlay(window, true).map_err(|e| e.to_string())?,
        }
        w.x.set_input_focus(window, InputFocus::None).map_err(|e| e.to_string())?;
        w.flush();
        Ok(w)
    }

    fn flush(&self) {
        let _ = self.x.connection().flush();
    }

    /// The window id.
    pub fn window(&self) -> u32 {
        self.window
    }

    /// The gamescope root size now (it can change with the output).
    pub fn root_size(&self) -> Option<(u16, u16)> {
        geometry(&self.x)
    }

    /// Before mapping: input focus on. Before unmapping: input focus off (`0`, written).
    pub fn set_shown(&self, shown: bool) -> Result<(), String> {
        let f = if shown { InputFocus::All } else { InputFocus::None };
        self.x.set_input_focus(self.window, f).map_err(|e| e.to_string())?;
        self.flush();
        Ok(())
    }

    /// Give the window the X keyboard focus once it is viewable (gamescope does this itself for
    /// the overlay it picks; a plain X server without a window manager does not). Returns
    /// whether it was done.
    pub fn try_focus(&self) -> bool {
        use x11rb::protocol::xproto::{InputFocus as XFocus, MapState};
        let c = self.x.connection();
        let viewable = c
            .get_window_attributes(self.window)
            .ok()
            .and_then(|r| r.reply().ok())
            .is_some_and(|a| a.map_state == MapState::VIEWABLE);
        if !viewable {
            return false;
        }
        let ok = c.set_input_focus(XFocus::PARENT, self.window, x11rb::CURRENT_TIME).is_ok();
        self.flush();
        ok
    }

    /// Is the window mapped and viewable?
    pub fn viewable(&self) -> bool {
        use x11rb::protocol::xproto::MapState;
        self.x
            .connection()
            .get_window_attributes(self.window)
            .ok()
            .and_then(|r| r.reply().ok())
            .is_some_and(|a| a.map_state == MapState::VIEWABLE)
    }

    /// Read back a property as CARDINAL values (tests and the doctor's L1-5 check).
    pub fn read(&self, atom: bathys_system::gamescope::x11::WindowAtom) -> Option<Vec<u32>> {
        self.x.get_cardinals(self.window, atom).ok().flatten()
    }
}
