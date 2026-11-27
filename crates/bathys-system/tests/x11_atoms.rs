// SPDX-License-Identifier: GPL-2.0-or-later
//! gamescope X11 atoms against a real X server (Xvfb). The root-window properties that
//! gamescope would publish are written by a second client, the way gamescope does
//! (CARDINAL/32), and read back through `GamescopeX11`; window properties set through
//! `GamescopeX11` are read back with an independent x11rb connection and with `xprop`.

use std::path::Path;
use std::process::Command;

use bathys_system::gamescope::x11::{FocusableWindow, GamescopeX11, InputFocus, WindowAtom};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt, CreateWindowAux, PropMode, WindowClass};
use x11rb::wrapper::ConnectionExt as _;

mod common;
use common::Xvfb;

fn xprop(args: &[&str]) -> Option<String> {
    let out = Command::new("xprop").args(args).output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
}

fn intern(conn: &impl Connection, name: &str) -> u32 {
    conn.intern_atom(false, name.as_bytes())
        .unwrap()
        .reply()
        .unwrap()
        .atom
}

#[test]
fn window_and_root_atoms() {
    let Some(x) = Xvfb::start() else { return };
    let gs = GamescopeX11::connect(Some(&x.display)).unwrap();

    // An overlay window, as bathys-overlay would create it.
    let conn = gs.connection();
    let win = conn.generate_id().unwrap();
    conn.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        win,
        gs.root(),
        0,
        0,
        1280,
        800,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new(),
    )
    .unwrap()
    .check()
    .unwrap();
    conn.map_window(win).unwrap().check().unwrap();

    gs.set_steam_overlay(win, true).unwrap();
    gs.set_input_focus(win, InputFocus::All).unwrap();
    gs.set_external_overlay(win, true).unwrap();
    gs.set_opacity(win, 1.0).unwrap();

    assert_eq!(
        gs.get_cardinals(win, WindowAtom::SteamOverlay).unwrap(),
        Some(vec![1])
    );
    assert_eq!(
        gs.get_cardinals(win, WindowAtom::SteamInputFocus).unwrap(),
        Some(vec![1])
    );
    assert_eq!(
        gs.get_cardinals(win, WindowAtom::ExternalOverlay).unwrap(),
        Some(vec![1])
    );

    // An independent client (like gamescope) sees CARDINAL/32 values.
    let (other, _) = x11rb::connect(Some(&x.display)).unwrap();
    for (name, want) in [
        ("STEAM_OVERLAY", 1u32),
        ("STEAM_INPUT_FOCUS", 1),
        ("_NET_WM_WINDOW_OPACITY", u32::MAX),
    ] {
        let reply = other
            .get_property(false, win, intern(&other, name), AtomEnum::ANY, 0, 16)
            .unwrap()
            .reply()
            .unwrap();
        assert_eq!(reply.type_, u32::from(AtomEnum::CARDINAL), "{name}");
        assert_eq!(reply.format, 32, "{name}");
        assert_eq!(
            reply.value32().unwrap().collect::<Vec<_>>(),
            vec![want],
            "{name}"
        );
    }

    // Hide: focus 0 is written as a value, pointer-only is 2.
    gs.set_input_focus(win, InputFocus::None).unwrap();
    assert_eq!(
        gs.get_cardinals(win, WindowAtom::SteamInputFocus).unwrap(),
        Some(vec![0])
    );
    gs.set_input_focus(win, InputFocus::PointerOnly).unwrap();
    assert_eq!(
        gs.get_cardinals(win, WindowAtom::SteamInputFocus).unwrap(),
        Some(vec![2])
    );

    // Cross-check with xprop when it is installed.
    let wid = format!("{win:#x}");
    if let Some(out) = xprop(&[
        "-display",
        &x.display,
        "-id",
        &wid,
        "STEAM_OVERLAY",
        "STEAM_INPUT_FOCUS",
        "GAMESCOPE_EXTERNAL_OVERLAY",
    ]) {
        assert!(out.contains("STEAM_OVERLAY(CARDINAL) = 1"), "{out}");
        assert!(out.contains("STEAM_INPUT_FOCUS(CARDINAL) = 2"), "{out}");
        assert!(
            out.contains("GAMESCOPE_EXTERNAL_OVERLAY(CARDINAL) = 1"),
            "{out}"
        );
    } else {
        eprintln!("note: xprop not installed, cross-check skipped");
    }

    // Clearing deletes the property.
    gs.set_external_overlay(win, false).unwrap();
    gs.set_steam_overlay(win, false).unwrap();
    assert_eq!(
        gs.get_cardinals(win, WindowAtom::ExternalOverlay).unwrap(),
        None
    );
    assert_eq!(
        gs.get_cardinals(win, WindowAtom::SteamOverlay).unwrap(),
        None
    );
    if let Some(out) = xprop(&["-display", &x.display, "-id", &wid, "STEAM_OVERLAY"]) {
        assert!(out.contains("not found"), "{out}");
    }

    // Plain Xvfb is not gamescope.
    assert!(!gs.is_gamescope().unwrap());
    assert!(!gs.root_state().unwrap().is_gamescope());

    // Publish root state the way gamescope does (steamcompmgr.cpp XChangeProperty calls).
    let root = gs.root();
    let set = |name: &str, vals: &[u32]| {
        other
            .change_property32(
                PropMode::REPLACE,
                root,
                intern(&other, name),
                AtomEnum::CARDINAL,
                vals,
            )
            .unwrap()
            .check()
            .unwrap();
    };
    set("GAMESCOPE_PID", &[4242]);
    set("GAMESCOPE_XWAYLAND_SERVER_ID", &[0]);
    set("GAMESCOPE_FOCUSED_APP", &[1091500]);
    set("GAMESCOPE_FOCUSED_APP_GFX", &[1091500]);
    set("GAMESCOPE_FOCUSED_WINDOW", &[0x60_0003]);
    set("GAMESCOPE_FOCUSABLE_APPS", &[769, 1091500]);
    set(
        "GAMESCOPE_FOCUSABLE_WINDOWS",
        &[0x40_0002, 769, 100, 0x60_0003, 1091500, 200],
    );
    set("GAMESCOPECTRL_BASELAYER_APPID", &[1091500, 769]);
    set("GAMESCOPE_DISPLAY_IS_EXTERNAL", &[0]);

    let st = gs.root_state().unwrap();
    assert!(st.is_gamescope());
    assert!(gs.is_gamescope().unwrap());
    assert_eq!(st.gamescope_pid, Some(4242));
    assert_eq!(st.xwayland_server_id, Some(0));
    assert_eq!(st.focused_app, Some(1091500));
    assert_eq!(st.focused_app_gfx, Some(1091500));
    assert_eq!(st.focused_window, Some(0x60_0003));
    assert_eq!(st.focusable_apps, vec![769, 1091500]);
    assert_eq!(
        st.focusable_windows,
        vec![
            FocusableWindow {
                window: 0x40_0002,
                appid: 769,
                pid: 100
            },
            FocusableWindow {
                window: 0x60_0003,
                appid: 1091500,
                pid: 200
            },
        ]
    );
    assert_eq!(st.baselayer_appids, vec![1091500, 769]);
    assert_eq!(st.display_is_external, Some(false));
    assert_eq!(st.look_g22, None);

    // Focus cleared: gamescope writes a zero-length property.
    set("GAMESCOPE_FOCUSED_APP", &[]);
    assert_eq!(gs.root_state().unwrap().focused_app, None);
}

#[test]
fn look_atoms() {
    let Some(x) = Xvfb::start() else { return };
    let gs = GamescopeX11::connect(Some(&x.display)).unwrap();

    gs.set_look_atoms(
        Some(Path::new(
            "/home/deck/.local/share/bathysphere/looks/warm.cube",
        )),
        None,
    )
    .unwrap();
    let st = gs.root_state().unwrap();
    assert_eq!(
        st.look_g22.as_deref(),
        Some("/home/deck/.local/share/bathysphere/looks/warm.cube")
    );
    assert_eq!(st.look_pq, None);
    if let Some(out) = xprop(&["-display", &x.display, "-root", "GAMESCOPE_COLOR_LOOK_G22"]) {
        assert!(out.contains("GAMESCOPE_COLOR_LOOK_G22(STRING) = \"/home/deck/.local/share/bathysphere/looks/warm.cube\""), "{out}");
    }

    // Relative paths are refused before anything is written.
    assert_eq!(
        gs.set_look_atoms(Some(Path::new("warm.cube")), None)
            .unwrap_err()
            .code(),
        "EINVAL"
    );
    assert!(gs.root_state().unwrap().look_g22.is_some());

    // Interop with the xprop way of setting it (as Reshadeck does for the ReShade atom).
    if xprop(&["-version"]).is_some() {
        let status = Command::new("xprop")
            .args([
                "-display",
                &x.display,
                "-root",
                "-f",
                "GAMESCOPE_COLOR_LOOK_PQ",
                "8s",
                "-set",
                "GAMESCOPE_COLOR_LOOK_PQ",
                "/tmp/pq.cube",
            ])
            .status()
            .unwrap();
        assert!(status.success());
        assert_eq!(
            gs.root_state().unwrap().look_pq.as_deref(),
            Some("/tmp/pq.cube")
        );
    }

    gs.set_look_atoms(None, None).unwrap();
    let st = gs.root_state().unwrap();
    assert_eq!((st.look_g22, st.look_pq), (None, None));
}

#[test]
fn connect_failure_is_an_error() {
    let err = GamescopeX11::connect(Some(":4999")).unwrap_err();
    assert_eq!(err.code(), "EINTERNAL");
}

/// A stopped Xwayland (SIGSTOP, deadlock) accepts the connection and never answers the
/// setup request. `gamescope::probe` must still return, with the X part unknown, and the
/// blocked worker thread must end too: otherwise dropping the tokio runtime (hostd's
/// shutdown) would wait for it forever.
#[test]
fn probe_survives_a_stalled_x_server() {
    use bathys_system::gamescope::session::{GamescopeSession, SessionSource};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    // X display N listens on TCP 6000 + N; find a free one.
    let (listener, n) = (100..200)
        .find_map(|n| {
            TcpListener::bind(("127.0.0.1", 6000 + n))
                .ok()
                .map(|l| (l, n))
        })
        .expect("no free X TCP port");
    // Accept and hold every connection without ever replying (thread ends with the process).
    std::thread::spawn(move || {
        let mut held = Vec::new();
        for c in listener.incoming() {
            held.push(c);
        }
    });

    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let session = GamescopeSession {
            wayland_display: "/nonexistent/gamescope-0".into(),
            x_display: Some(format!("127.0.0.1:{n}")),
            runtime_dir: None,
            source: SessionSource::Environment,
        };
        let start = Instant::now();
        let probe = rt.block_on(bathys_system::gamescope::probe(Some(session), None));
        let took = start.elapsed();
        // Dropping the runtime waits for blocking-pool threads: this is what used to hang.
        drop(rt);
        tx.send((probe, took, start.elapsed())).unwrap();
    });
    let (probe, took, with_shutdown) = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("probe or runtime shutdown hung on a stalled X server");
    assert!(took < Duration::from_secs(6), "probe took {took:?}");
    assert!(
        with_shutdown < Duration::from_secs(10),
        "runtime shutdown took {with_shutdown:?}"
    );
    assert!(probe.root.is_none());
    assert!(!probe.present());
    assert!(probe.hotkey_issues.is_empty());
}

/// `with_x11` against a live server returns the closure's result.
#[tokio::test]
async fn with_x11_runs_on_a_live_server() {
    let Some(x) = Xvfb::start() else { return };
    let root = bathys_system::gamescope::x11::with_x11(
        Some(x.display.clone()),
        std::time::Duration::from_secs(5),
        |gs| Ok(gs.root()),
    )
    .await
    .unwrap();
    assert_ne!(root, 0);
}
