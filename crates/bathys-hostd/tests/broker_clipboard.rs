// SPDX-License-Identifier: GPL-2.0-or-later
//! The X11 clipboard backend of `clipboard.write` against a real X server (Xvfb): the text is
//! served as `UTF8_STRING`, `STRING` and through `TARGETS`; a newer write replaces it; a server
//! with an MIT-MAGIC-COOKIE-1 is reached with the cookie from `XAUTHORITY` only. Skipped (with a
//! message) when `Xvfb` is not installed.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, CreateWindowAux, WindowClass};
use x11rb::protocol::Event;

use bathys_hostd::broker::clipboard::x11::connect;
use bathys_hostd::broker::clipboard::{ClipboardBackend, X11Clipboard};
use bathys_hostd::types::ErrorCode;

struct Xvfb {
    child: Child,
    display: String,
}

impl Drop for Xvfb {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn find(prog: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?.to_str()?.split(':').map(|d| Path::new(d).join(prog)).find(|p| p.is_file())
}

/// A private Xvfb on a display it picks itself (`-displayfd`), so parallel tests never share
/// one.
fn xvfb(auth: Option<&Path>) -> Option<Xvfb> {
    use std::io::BufRead;
    let bin = find("Xvfb")?;
    let mut cmd = Command::new(bin);
    cmd.args(["-displayfd", "1", "-nolisten", "tcp", "-screen", "0", "320x240x24"]);
    if let Some(a) = auth {
        cmd.arg("-auth").arg(a);
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut line = String::new();
    let stdout = child.stdout.take()?;
    std::io::BufReader::new(stdout).read_line(&mut line).ok()?;
    let num: u32 = line.trim().parse().ok()?;
    Some(Xvfb { child, display: format!(":{num}") })
}

/// Ask for `CLIPBOARD` as `target` like a paste would, returning the property bytes.
fn paste(display: &str, xauth: Option<&Path>, target: &[u8]) -> Option<Vec<u8>> {
    let (conn, screen) = connect(display, xauth).ok()?;
    let root = conn.setup().roots[screen].root;
    let win = conn.generate_id().ok()?;
    conn.create_window(0, win, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::new())
        .ok()?
        .check()
        .ok()?;
    let atom = |n: &[u8]| conn.intern_atom(false, n).unwrap().reply().unwrap().atom;
    let (clipboard, tgt, prop) = (atom(b"CLIPBOARD"), atom(target), atom(b"BATHYS_TEST_PASTE"));
    conn.convert_selection(win, clipboard, tgt, prop, x11rb::CURRENT_TIME).ok()?;
    conn.flush().ok()?;
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(5) {
        match conn.poll_for_event().ok()? {
            Some(Event::SelectionNotify(e)) => {
                if e.property == x11rb::NONE {
                    return None;
                }
                let r = conn.get_property(true, win, prop, AtomEnum::ANY, 0, u32::MAX / 4).ok()?.reply().ok()?;
                return Some(r.value);
            }
            Some(_) => {}
            None => std::thread::sleep(Duration::from_millis(10)),
        }
    }
    None
}

fn env(display: &str, xauth: Option<&Path>) -> Vec<(&'static str, String)> {
    let mut v = vec![("DISPLAY", display.to_owned())];
    if let Some(a) = xauth {
        v.push(("XAUTHORITY", a.display().to_string()));
    }
    v
}

#[test]
fn writes_are_pasteable_and_replaced_by_newer_writes() {
    let Some(x) = xvfb(None) else {
        eprintln!("SKIPPED: Xvfb is not installed");
        return;
    };
    let text = "Copied from a plugin: héllo ✓";
    X11Clipboard.write_text(text, &env(&x.display, None)).unwrap();
    assert_eq!(paste(&x.display, None, b"UTF8_STRING").as_deref(), Some(text.as_bytes()));
    assert_eq!(paste(&x.display, None, b"text/plain;charset=utf-8").as_deref(), Some(text.as_bytes()));
    let latin1 = paste(&x.display, None, b"STRING").unwrap();
    assert_eq!(latin1, "Copied from a plugin: h\u{e9}llo ?".chars().map(|c| c as u8).collect::<Vec<u8>>());
    let targets = paste(&x.display, None, b"TARGETS").unwrap();
    assert_eq!(targets.len(), 5 * 4, "five atoms");
    assert!(paste(&x.display, None, b"image/png").is_none(), "unknown targets are refused");

    X11Clipboard.write_text("second", &env(&x.display, None)).unwrap();
    assert_eq!(paste(&x.display, None, b"UTF8_STRING").as_deref(), Some(&b"second"[..]));
    let big = "x".repeat(64 * 1024);
    X11Clipboard.write_text(&big, &env(&x.display, None)).unwrap();
    assert_eq!(paste(&x.display, None, b"UTF8_STRING").map(|v| v.len()), Some(64 * 1024));
}

#[test]
fn the_cookie_comes_from_xauthority_only() {
    let dir = tempfile::tempdir().unwrap();
    let auth = dir.path().join("Xauthority");
    // family WILD (any address), display "" (any), MIT-MAGIC-COOKIE-1, 16 bytes.
    let cookie = [0x5au8; 16];
    let mut f = 0xffffu16.to_be_bytes().to_vec();
    for field in [&b""[..], b"", b"MIT-MAGIC-COOKIE-1", &cookie] {
        f.extend_from_slice(&(field.len() as u16).to_be_bytes());
        f.extend_from_slice(field);
    }
    std::fs::write(&auth, &f).unwrap();
    let Some(x) = xvfb(Some(&auth)) else {
        eprintln!("SKIPPED: Xvfb is not installed");
        return;
    };
    // hostd's own environment never supplies a cookie: without XAUTHORITY in the gamescope
    // environment the server refuses the connection.
    let e = X11Clipboard
        .write_text("x", &[("DISPLAY", x.display.clone()), ("XAUTHORITY", "/nonexistent".into())])
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Enotsup);
    X11Clipboard.write_text("with cookie", &env(&x.display, Some(&auth))).unwrap();
    assert_eq!(paste(&x.display, Some(&auth), b"UTF8_STRING").as_deref(), Some(&b"with cookie"[..]));
}

#[test]
fn no_display_is_enotsup() {
    let e = X11Clipboard.write_text("x", &[]).unwrap_err();
    assert_eq!(e.code, ErrorCode::Enotsup);
    let e = X11Clipboard.write_text("x", &[("DISPLAY", ":9999".into())]).unwrap_err();
    assert_eq!(e.code, ErrorCode::Enotsup);
}
