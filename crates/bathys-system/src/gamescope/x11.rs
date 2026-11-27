// SPDX-License-Identifier: GPL-2.0-or-later
//! gamescope's X11 window and root-window atoms, through x11rb (pure Rust, no Xlib).
//!
//! Names, types and meanings verified in gamescope `src/steamcompmgr.cpp` at `eb458f7`:
//!
//! **Window properties** (read by gamescope at map time and on every `PropertyNotify`, no
//! ownership check; CARDINAL/32; absent = 0):
//!
//! | Atom | Meaning |
//! |---|---|
//! | `STEAM_OVERLAY` | window competes for the Steam overlay slot (the only slot that can take input) |
//! | `STEAM_INPUT_FOCUS` | `1`: the overlay takes keyboard, mouse and touch; `2`: mouse and touch only, keyboard stays with the game; `0`: none |
//! | `GAMESCOPE_EXTERNAL_OVERLAY` | display-only external overlay slot (mangoapp uses it; never gets input) |
//! | `_NET_WM_WINDOW_OPACITY` | layer alpha (`0xffffffff` = opaque); Steam hides its overlay this way |
//!
//! The interactive overlay is the highest-opacity `STEAM_OVERLAY` window that is full width
//! or has `STEAM_INPUT_FOCUS` (since gamescope `df25cc1`, 3.16.31; older builds require
//! width > 1200). SPEC §8.3: in overlay mode `bathys-overlay` sets `STEAM_OVERLAY=1`,
//! `STEAM_INPUT_FOCUS=1` while shown and `0` when hidden, and uses
//! `GAMESCOPE_EXTERNAL_OVERLAY` only as a fallback.
//!
//! **Root-window properties** gamescope publishes (read-only for us):
//!
//! | Atom | Type | Meaning |
//! |---|---|---|
//! | `GAMESCOPE_FOCUSED_APP` | CARDINAL | Steam app id of the focused app (steam mode; absent when 0) |
//! | `GAMESCOPE_FOCUSED_APP_GFX` | CARDINAL | app id of the focused base-layer (graphics) app |
//! | `GAMESCOPE_FOCUSED_WINDOW` | CARDINAL | X window id of the focused window |
//! | `GAMESCOPE_FOCUSABLE_APPS` | CARDINAL[] | app ids that can be focused |
//! | `GAMESCOPE_FOCUSABLE_WINDOWS` | CARDINAL[] | `[window, appid, pid]` triplets |
//! | `GAMESCOPECTRL_BASELAYER_APPID` | CARDINAL[] | Steam's focus request (written by Steam) |
//! | `GAMESCOPE_PID` | CARDINAL | gamescope's pid (on every Xwayland root gamescope starts) |
//! | `GAMESCOPE_XWAYLAND_SERVER_ID` | CARDINAL | index of this Xwayland server |
//! | `GAMESCOPE_DISPLAY_IS_EXTERNAL` | CARDINAL | 1 when the output is an external display |
//! | `GAMESCOPE_COLOR_LOOK_G22`, `GAMESCOPE_COLOR_LOOK_PQ` | STRING | path of the 3D LUT `.cube` look for SDR (gamma 2.2) / HDR (PQ) content; deleting or emptying clears it |
//!
//! The focus properties live on the root of the *first* Xwayland server (`DISPLAY`, where
//! Steam runs). The calls here are synchronous and each costs one or two local round
//! trips. x11rb has no timeouts, so a stopped or deadlocked Xwayland blocks the calling
//! thread; from tokio code use [`with_x11`], which runs the work on the blocking pool and,
//! on timeout, shuts the socket down so the blocked thread ends as well (a plain
//! `spawn_blocking` + `timeout` would leave it stuck and make the runtime's shutdown hang).

use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode, Window};
use x11rb::reexports::x11rb_protocol::{parse_display::parse_display, xauth::get_auth};
use x11rb::rust_connection::{DefaultStream, RustConnection};
use x11rb::wrapper::ConnectionExt as _;

use crate::error::{Error, Result};

macro_rules! atoms {
    ($($field:ident => $name:literal,)*) => {
        /// Interned atoms used by this module.
        #[derive(Debug, Clone, Copy)]
        #[allow(non_snake_case, missing_docs)]
        pub struct Atoms { $(pub $field: u32,)* }

        impl Atoms {
            #[allow(non_snake_case)]
            fn intern(conn: &RustConnection) -> Result<Atoms> {
                $(let $field = conn.intern_atom(false, $name.as_bytes())?;)*
                Ok(Atoms { $($field: $field.reply()?.atom,)* })
            }
        }
    };
}

atoms! {
    STEAM_OVERLAY => "STEAM_OVERLAY",
    STEAM_INPUT_FOCUS => "STEAM_INPUT_FOCUS",
    GAMESCOPE_EXTERNAL_OVERLAY => "GAMESCOPE_EXTERNAL_OVERLAY",
    NET_WM_WINDOW_OPACITY => "_NET_WM_WINDOW_OPACITY",
    GAMESCOPE_FOCUSED_APP => "GAMESCOPE_FOCUSED_APP",
    GAMESCOPE_FOCUSED_APP_GFX => "GAMESCOPE_FOCUSED_APP_GFX",
    GAMESCOPE_FOCUSED_WINDOW => "GAMESCOPE_FOCUSED_WINDOW",
    GAMESCOPE_FOCUSABLE_APPS => "GAMESCOPE_FOCUSABLE_APPS",
    GAMESCOPE_FOCUSABLE_WINDOWS => "GAMESCOPE_FOCUSABLE_WINDOWS",
    GAMESCOPECTRL_BASELAYER_APPID => "GAMESCOPECTRL_BASELAYER_APPID",
    GAMESCOPE_PID => "GAMESCOPE_PID",
    GAMESCOPE_XWAYLAND_SERVER_ID => "GAMESCOPE_XWAYLAND_SERVER_ID",
    GAMESCOPE_DISPLAY_IS_EXTERNAL => "GAMESCOPE_DISPLAY_IS_EXTERNAL",
    GAMESCOPE_COLOR_LOOK_G22 => "GAMESCOPE_COLOR_LOOK_G22",
    GAMESCOPE_COLOR_LOOK_PQ => "GAMESCOPE_COLOR_LOOK_PQ",
}

/// The window properties this module writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum WindowAtom {
    /// `STEAM_OVERLAY`
    SteamOverlay,
    /// `STEAM_INPUT_FOCUS`
    SteamInputFocus,
    /// `GAMESCOPE_EXTERNAL_OVERLAY`
    ExternalOverlay,
}

impl WindowAtom {
    /// The X atom name.
    pub fn name(self) -> &'static str {
        match self {
            WindowAtom::SteamOverlay => "STEAM_OVERLAY",
            WindowAtom::SteamInputFocus => "STEAM_INPUT_FOCUS",
            WindowAtom::ExternalOverlay => "GAMESCOPE_EXTERNAL_OVERLAY",
        }
    }
}

/// `STEAM_INPUT_FOCUS` values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InputFocus {
    /// `0`: the overlay takes no input.
    None,
    /// `1`: keyboard, mouse and touch go to the overlay.
    All,
    /// `2`: mouse and touch go to the overlay, the keyboard stays with the game.
    PointerOnly,
}

impl InputFocus {
    /// CARDINAL value.
    pub fn value(self) -> u32 {
        match self {
            InputFocus::None => 0,
            InputFocus::All => 1,
            InputFocus::PointerOnly => 2,
        }
    }
}

/// One entry of `GAMESCOPE_FOCUSABLE_WINDOWS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FocusableWindow {
    /// X window id.
    pub window: u32,
    /// Steam app id (0 for none).
    pub appid: u32,
    /// Process id.
    pub pid: u32,
}

/// gamescope's root-window state, as published on the X root.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RootState {
    /// `GAMESCOPE_FOCUSED_APP`.
    pub focused_app: Option<u32>,
    /// `GAMESCOPE_FOCUSED_APP_GFX`.
    pub focused_app_gfx: Option<u32>,
    /// `GAMESCOPE_FOCUSED_WINDOW`.
    pub focused_window: Option<u32>,
    /// `GAMESCOPE_FOCUSABLE_APPS`.
    pub focusable_apps: Vec<u32>,
    /// `GAMESCOPE_FOCUSABLE_WINDOWS`, decoded from triplets.
    pub focusable_windows: Vec<FocusableWindow>,
    /// `GAMESCOPECTRL_BASELAYER_APPID` (Steam's request).
    pub baselayer_appids: Vec<u32>,
    /// `GAMESCOPE_PID`.
    pub gamescope_pid: Option<u32>,
    /// `GAMESCOPE_XWAYLAND_SERVER_ID`.
    pub xwayland_server_id: Option<u32>,
    /// `GAMESCOPE_DISPLAY_IS_EXTERNAL`.
    pub display_is_external: Option<bool>,
    /// `GAMESCOPE_COLOR_LOOK_G22` path, if set.
    pub look_g22: Option<String>,
    /// `GAMESCOPE_COLOR_LOOK_PQ` path, if set.
    pub look_pq: Option<String>,
}

impl RootState {
    /// The root carries gamescope's markers, i.e. this X server was started by gamescope.
    pub fn is_gamescope(&self) -> bool {
        self.gamescope_pid.is_some() || self.xwayland_server_id.is_some()
    }
}

/// Run `f` with a fresh [`GamescopeX11`] connection to `display` on tokio's blocking pool,
/// bounded by `timeout` (connect, handshake and everything `f` does). On timeout the socket
/// is shut down, so a thread blocked on a stopped X server returns (with an error) instead
/// of staying stuck; the result is then [`Error::Timeout`].
pub async fn with_x11<T, F>(display: Option<String>, timeout: Duration, f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&GamescopeX11) -> Result<T> + Send + 'static,
{
    let (tx, rx) = std::sync::mpsc::channel::<OwnedFd>();
    let task = tokio::task::spawn_blocking(move || {
        let x = GamescopeX11::connect_reporting(display.as_deref(), move |fd| {
            let _ = tx.send(fd);
        })?;
        f(&x)
    });
    match tokio::time::timeout(timeout, task).await {
        Ok(Ok(r)) => r,
        Ok(Err(join)) => Err(Error::X11(format!("X11 task failed: {join}"))),
        Err(_) => {
            // The socket may not exist yet (still connecting): wait for it off-runtime.
            // `recv` returns at once if it was sent, or fails when the task ends without one.
            std::thread::spawn(move || {
                if let Ok(fd) = rx.recv() {
                    // SAFETY: `fd` is an open descriptor we own (a dup of the X socket).
                    unsafe { libc::shutdown(fd.as_raw_fd(), libc::SHUT_RDWR) };
                }
            });
            Err(Error::Timeout("gamescope X11 server did not answer".into()))
        }
    }
}

/// A connection to one of gamescope's Xwayland servers.
pub struct GamescopeX11 {
    conn: RustConnection,
    root: Window,
    atoms: Atoms,
}

impl std::fmt::Debug for GamescopeX11 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GamescopeX11")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl GamescopeX11 {
    /// Connect to `display` (e.g. `":0"`; `None` = `$DISPLAY`) and intern the atoms.
    /// Blocks while the X server does not answer; see [`with_x11`] for a bounded variant.
    pub fn connect(display: Option<&str>) -> Result<Self> {
        Self::connect_reporting(display, |_| {})
    }

    /// Like [`GamescopeX11::connect`] (same address and Xauthority handling as
    /// `x11rb::connect`), handing a duplicate of the socket to `on_socket` before the X
    /// handshake, so another thread can abort a stalled server with `shutdown(2)`.
    fn connect_reporting(display: Option<&str>, on_socket: impl FnOnce(OwnedFd)) -> Result<Self> {
        let parsed = parse_display(display).map_err(|e| Error::X11(e.to_string()))?;
        let screen = usize::from(parsed.screen);
        let mut on_socket = Some(on_socket);
        let mut last_error = None;
        for addr in parsed.connect_instruction() {
            let (stream, (family, address)) = match DefaultStream::connect(&addr) {
                Ok(s) => s,
                Err(e) => {
                    last_error = Some(e);
                    continue;
                }
            };
            if let (Some(report), Ok(dup)) = (on_socket.take(), stream.as_fd().try_clone_to_owned())
            {
                report(dup);
            }
            // As x11rb::connect: auth problems mean "try without".
            let (auth_name, auth_data) = get_auth(family, &address, parsed.display)
                .unwrap_or(None)
                .unwrap_or_default();
            let conn = RustConnection::connect_to_stream_with_auth_info(
                stream, screen, auth_name, auth_data,
            )?;
            return Self::from_connection(conn, screen);
        }
        Err(Error::X11(format!(
            "cannot connect to X display {}: {}",
            display.unwrap_or("$DISPLAY"),
            last_error.map_or_else(|| "no address to try".to_string(), |e| e.to_string())
        )))
    }

    fn from_connection(conn: RustConnection, screen: usize) -> Result<Self> {
        let root = conn
            .setup()
            .roots
            .get(screen)
            .ok_or_else(|| Error::X11(format!("no screen {screen}")))?
            .root;
        let atoms = Atoms::intern(&conn)?;
        Ok(GamescopeX11 { conn, root, atoms })
    }

    /// The root window.
    pub fn root(&self) -> Window {
        self.root
    }

    /// The interned atoms.
    pub fn atoms(&self) -> &Atoms {
        &self.atoms
    }

    /// The underlying x11rb connection (to create windows, select events, ...).
    pub fn connection(&self) -> &RustConnection {
        &self.conn
    }

    fn window_atom(&self, a: WindowAtom) -> u32 {
        match a {
            WindowAtom::SteamOverlay => self.atoms.STEAM_OVERLAY,
            WindowAtom::SteamInputFocus => self.atoms.STEAM_INPUT_FOCUS,
            WindowAtom::ExternalOverlay => self.atoms.GAMESCOPE_EXTERNAL_OVERLAY,
        }
    }

    /// Set a window property to one CARDINAL/32 value.
    pub fn set_cardinal(&self, window: Window, atom: WindowAtom, value: u32) -> Result<()> {
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                self.window_atom(atom),
                AtomEnum::CARDINAL,
                &[value],
            )?
            .check()?;
        Ok(())
    }

    /// Delete a window property (gamescope then reads it as 0).
    pub fn clear(&self, window: Window, atom: WindowAtom) -> Result<()> {
        self.conn
            .delete_property(window, self.window_atom(atom))?
            .check()?;
        Ok(())
    }

    /// Read a window property as CARDINAL/32 values; `None` if absent or not 32-bit.
    pub fn get_cardinals(&self, window: Window, atom: WindowAtom) -> Result<Option<Vec<u32>>> {
        self.cardinals(window, self.window_atom(atom))
    }

    /// `STEAM_OVERLAY=1` (`true`) or delete it (`false`).
    pub fn set_steam_overlay(&self, window: Window, on: bool) -> Result<()> {
        if on {
            self.set_cardinal(window, WindowAtom::SteamOverlay, 1)
        } else {
            self.clear(window, WindowAtom::SteamOverlay)
        }
    }

    /// `STEAM_INPUT_FOCUS` to `focus` (written as a value, including `0`, as SPEC §8.3 asks).
    pub fn set_input_focus(&self, window: Window, focus: InputFocus) -> Result<()> {
        self.set_cardinal(window, WindowAtom::SteamInputFocus, focus.value())
    }

    /// `GAMESCOPE_EXTERNAL_OVERLAY=1` (`true`) or delete it (`false`).
    pub fn set_external_overlay(&self, window: Window, on: bool) -> Result<()> {
        if on {
            self.set_cardinal(window, WindowAtom::ExternalOverlay, 1)
        } else {
            self.clear(window, WindowAtom::ExternalOverlay)
        }
    }

    /// `_NET_WM_WINDOW_OPACITY` from 0.0 (transparent) to 1.0 (opaque).
    pub fn set_opacity(&self, window: Window, opacity: f32) -> Result<()> {
        let v = (f64::from(opacity.clamp(0.0, 1.0)) * f64::from(u32::MAX)).round() as u32;
        self.conn
            .change_property32(
                PropMode::REPLACE,
                window,
                self.atoms.NET_WM_WINDOW_OPACITY,
                AtomEnum::CARDINAL,
                &[v],
            )?
            .check()?;
        Ok(())
    }

    fn cardinals(&self, window: Window, atom: u32) -> Result<Option<Vec<u32>>> {
        let reply = self
            .conn
            .get_property(false, window, atom, AtomEnum::ANY, 0, 1 << 16)?
            .reply()?;
        if reply.type_ == u32::from(AtomEnum::NONE) {
            return Ok(None);
        }
        Ok(reply.value32().map(|it| it.collect()))
    }

    fn string(&self, window: Window, atom: u32) -> Result<Option<String>> {
        let reply = self
            .conn
            .get_property(false, window, atom, AtomEnum::ANY, 0, 1 << 16)?
            .reply()?;
        if reply.type_ == u32::from(AtomEnum::NONE) || reply.format != 8 {
            return Ok(None);
        }
        let bytes = reply.value.split(|b| *b == 0).next().unwrap_or(&[]);
        Ok((!bytes.is_empty()).then(|| String::from_utf8_lossy(bytes).into_owned()))
    }

    /// Read gamescope's root-window state.
    pub fn root_state(&self) -> Result<RootState> {
        let a = &self.atoms;
        let one = |atom| -> Result<Option<u32>> {
            Ok(self
                .cardinals(self.root, atom)?
                .and_then(|v| v.first().copied()))
        };
        let many =
            |atom| -> Result<Vec<u32>> { Ok(self.cardinals(self.root, atom)?.unwrap_or_default()) };
        let focusable_windows = many(a.GAMESCOPE_FOCUSABLE_WINDOWS)?
            .chunks_exact(3)
            .map(|c| FocusableWindow {
                window: c[0],
                appid: c[1],
                pid: c[2],
            })
            .collect();
        Ok(RootState {
            focused_app: one(a.GAMESCOPE_FOCUSED_APP)?,
            focused_app_gfx: one(a.GAMESCOPE_FOCUSED_APP_GFX)?,
            focused_window: one(a.GAMESCOPE_FOCUSED_WINDOW)?,
            focusable_apps: many(a.GAMESCOPE_FOCUSABLE_APPS)?,
            focusable_windows,
            baselayer_appids: many(a.GAMESCOPECTRL_BASELAYER_APPID)?,
            gamescope_pid: one(a.GAMESCOPE_PID)?,
            xwayland_server_id: one(a.GAMESCOPE_XWAYLAND_SERVER_ID)?,
            display_is_external: one(a.GAMESCOPE_DISPLAY_IS_EXTERNAL)?.map(|v| v != 0),
            look_g22: self.string(self.root, a.GAMESCOPE_COLOR_LOOK_G22)?,
            look_pq: self.string(self.root, a.GAMESCOPE_COLOR_LOOK_PQ)?,
        })
    }

    /// Whether this X server's root carries gamescope's markers.
    pub fn is_gamescope(&self) -> Result<bool> {
        let a = &self.atoms;
        Ok(self.cardinals(self.root, a.GAMESCOPE_PID)?.is_some()
            || self
                .cardinals(self.root, a.GAMESCOPE_XWAYLAND_SERVER_ID)?
                .is_some())
    }

    /// Set (or with `None`, delete) the root look atoms. gamescope loads the `.cube` file
    /// at the given path itself; the path must be absolute and readable by the user
    /// gamescope runs as. A missing or invalid file clears that look.
    pub fn set_look_atoms(&self, g22: Option<&Path>, pq: Option<&Path>) -> Result<()> {
        for (atom, path) in [
            (self.atoms.GAMESCOPE_COLOR_LOOK_G22, g22),
            (self.atoms.GAMESCOPE_COLOR_LOOK_PQ, pq),
        ] {
            match path {
                Some(p) => {
                    use std::os::unix::ffi::OsStrExt;
                    if !p.is_absolute() {
                        return Err(Error::invalid(format!(
                            "look path must be absolute: {}",
                            p.display()
                        )));
                    }
                    self.conn
                        .change_property8(
                            PropMode::REPLACE,
                            self.root,
                            atom,
                            AtomEnum::STRING,
                            p.as_os_str().as_bytes(),
                        )?
                        .check()?;
                }
                None => {
                    self.conn.delete_property(self.root, atom)?.check()?;
                }
            }
        }
        self.conn.flush()?;
        Ok(())
    }
}
