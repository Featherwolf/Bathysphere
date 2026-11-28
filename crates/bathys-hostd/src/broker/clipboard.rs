// SPDX-License-Identifier: GPL-2.0-or-later
//! `clipboard.write` (`clipboard.write`, §5.3). Owner: M2.
//!
//! Only within 2 s of a user activation of the plugin, one write per activation (the
//! dispatcher consumes it); refused for 60 s after a host Copy button
//! ([`super::Broker::note_host_copy`], checked before the activation is consumed); text ≤ 64 KiB
//! (the params) into the session clipboard through a [`ClipboardBackend`].
//!
//! The production backend, [`X11Clipboard`], owns the `CLIPBOARD` selection on gamescope's
//! Xwayland (`DISPLAY` and `XAUTHORITY` from the gamescope environment, §2; hostd's own
//! environment is never used): each write opens a fresh connection with a hidden window, takes
//! the selection with a server timestamp (ICCCM), and a thread serves `TARGETS`,
//! `UTF8_STRING`, `text/plain;charset=utf-8`, `STRING` (Latin-1) and `TEXT` requests until
//! another client takes the selection (a newer write included) or the X server goes away.
//! 64 KiB always fits one property, so `INCR` is never needed. gamescope's Wayland socket
//! offers no data-control protocol and a background daemon cannot set a Wayland selection
//! (that needs an input serial), so there is no Wayland backend: without a gamescope
//! `DISPLAY` (Desktop Mode) the method is `ENOTSUP` with that reason.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use bathys_proto::caps::CLIPBOARD_LOCKOUT_AFTER_HOST_COPY_MS;
use bathys_proto::rpc::broker::{self as b, methods, BrokerMethod};

use super::{blocking, Shared};
use crate::types::{rpc_err, CallCtx, ErrorCode, RpcResult};

/// How long a clipboard write may take (connecting to a stalled X server included).
pub const WRITE_TIMEOUT: Duration = Duration::from_secs(3);

/// Where `clipboard.write` puts its text.
pub trait ClipboardBackend: Send + Sync + fmt::Debug {
    /// Put `text` into the session clipboard. `env` is the gamescope environment
    /// (`DISPLAY`, `GAMESCOPE_WAYLAND_DISPLAY`, `XAUTHORITY`). Blocking; called off the async
    /// runtime. Errors: `ENOTSUP` (no session clipboard reachable, with the reason),
    /// `EBUSY` (another client kept the selection), `EINTERNAL`.
    fn write_text(&self, text: &str, env: &[(&'static str, String)]) -> RpcResult<()>;
}

/// `EPERM` while the host-copy lockout runs (§5.3).
pub(super) fn check_lockout(sh: &Shared) -> RpcResult<()> {
    let at = *sh.host_copy_at.lock().unwrap_or_else(|p| p.into_inner());
    if at.is_some_and(|t| t.elapsed() < Duration::from_millis(CLIPBOARD_LOCKOUT_AFTER_HOST_COPY_MS)) {
        return Err(rpc_err(ErrorCode::Eperm, "clipboard.write is refused for 60 s after a host Copy button was used"));
    }
    Ok(())
}

/// Serve one of this file's methods; `p` is already normalized and authorized.
pub(super) async fn handle(sh: &Arc<Shared>, _call: &CallCtx, method: &str, p: Value) -> RpcResult<Value> {
    if method != methods::ClipboardWrite::NAME {
        return Err(rpc_err(ErrorCode::Einval, format!("unknown method `{method}`")));
    }
    let p = b::parse_params::<methods::ClipboardWrite>(&p)?;
    let env = sh.ctx.gamescope_env();
    let backend = sh.cfg.clipboard.clone();
    match tokio::time::timeout(WRITE_TIMEOUT, blocking(move || backend.write_text(&p.text, &env))).await {
        Ok(r) => r?,
        Err(_) => return Err(rpc_err(ErrorCode::Etimedout, "the session clipboard did not answer")),
    }
    b::result_value::<methods::ClipboardWrite>(&b::Empty {})
}

/// A clipboard that records writes (tests and the fake host config).
#[derive(Debug, Default)]
pub struct RecordingClipboard {
    writes: Mutex<Vec<String>>,
}

impl RecordingClipboard {
    /// Every text written so far.
    pub fn writes(&self) -> Vec<String> {
        self.writes.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}

impl ClipboardBackend for RecordingClipboard {
    fn write_text(&self, text: &str, _env: &[(&'static str, String)]) -> RpcResult<()> {
        self.writes.lock().unwrap_or_else(|p| p.into_inner()).push(text.to_owned());
        Ok(())
    }
}

/// The gamescope X11 clipboard (see the module docs).
#[derive(Debug, Default)]
pub struct X11Clipboard;

impl ClipboardBackend for X11Clipboard {
    fn write_text(&self, text: &str, env: &[(&'static str, String)]) -> RpcResult<()> {
        let display =
            env.iter().find(|(k, _)| *k == "DISPLAY").map(|(_, v)| v.clone()).filter(|v| !v.is_empty()).ok_or_else(
                || {
                    rpc_err(
                        ErrorCode::Enotsup,
                        "no gamescope X display: the session clipboard is available in Game Mode only",
                    )
                },
            )?;
        let xauthority = env.iter().find(|(k, _)| *k == "XAUTHORITY").map(|(_, v)| std::path::PathBuf::from(v));
        x11::own_clipboard(&display, xauthority.as_deref(), text.as_bytes().to_vec())
    }
}

/// The X11 selection owner.
pub mod x11 {
    use std::io::Read;
    use std::path::Path;

    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{
        Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt as _, CreateWindowAux, EventMask, PropMode,
        SelectionNotifyEvent, SelectionRequestEvent, Window, WindowClass, SELECTION_NOTIFY_EVENT,
    };
    use x11rb::protocol::Event;
    use x11rb::reexports::x11rb_protocol::parse_display::parse_display;
    use x11rb::reexports::x11rb_protocol::xauth::Family;
    use x11rb::rust_connection::{DefaultStream, RustConnection};
    use x11rb::wrapper::ConnectionExt as _;

    use crate::types::{rpc_err, ErrorCode, RpcError, RpcResult};

    const MIT_MAGIC_COOKIE_1: &[u8] = b"MIT-MAGIC-COOKIE-1";
    /// The largest Xauthority file read.
    const MAX_XAUTH_BYTES: u64 = 64 * 1024;

    fn x11_err(e: impl std::fmt::Display) -> RpcError {
        rpc_err(ErrorCode::Enotsup, format!("the gamescope X server is not usable: {e}"))
    }

    struct Atoms {
        clipboard: Atom,
        targets: Atom,
        utf8: Atom,
        text: Atom,
        plain_utf8: Atom,
        stamp: Atom,
    }

    impl Atoms {
        fn intern(conn: &RustConnection) -> RpcResult<Atoms> {
            let get = |name: &[u8]| -> RpcResult<Atom> {
                Ok(conn.intern_atom(false, name).map_err(x11_err)?.reply().map_err(x11_err)?.atom)
            };
            Ok(Atoms {
                clipboard: get(b"CLIPBOARD")?,
                targets: get(b"TARGETS")?,
                utf8: get(b"UTF8_STRING")?,
                text: get(b"TEXT")?,
                plain_utf8: get(b"text/plain;charset=utf-8")?,
                stamp: get(b"_BATHYS_CLIPBOARD_STAMP")?,
            })
        }
    }

    /// One `.Xauthority` entry.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct AuthEntry {
        /// Address family (Xauthority's u16).
        pub family: u16,
        /// Address bytes.
        pub address: Vec<u8>,
        /// Display number as text (empty = any).
        pub number: Vec<u8>,
        /// Authorization protocol name.
        pub name: Vec<u8>,
        /// Authorization data.
        pub data: Vec<u8>,
    }

    /// Parse an `.Xauthority` file (big-endian u16 family, then four u16-length-prefixed fields
    /// per entry). A truncated trailing entry ends the list.
    pub fn parse_xauthority(bytes: &[u8]) -> Vec<AuthEntry> {
        let mut out = Vec::new();
        let mut i = 0usize;
        let u16_at = |i: usize| -> Option<u16> { bytes.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]])) };
        let field = |i: &mut usize| -> Option<Vec<u8>> {
            let n = u16_at(*i)? as usize;
            let v = bytes.get(*i + 2..*i + 2 + n)?.to_vec();
            *i += 2 + n;
            Some(v)
        };
        while i < bytes.len() {
            let Some(family) = u16_at(i) else { break };
            let mut j = i + 2;
            let (Some(address), Some(number), Some(name), Some(data)) =
                (field(&mut j), field(&mut j), field(&mut j), field(&mut j))
            else {
                break;
            };
            out.push(AuthEntry { family, address, number, name, data });
            i = j;
        }
        out
    }

    /// The MIT-MAGIC-COOKIE-1 for a peer, as `x11rb_protocol::xauth::get_auth` matches it, but
    /// from an explicit file.
    pub fn find_cookie(entries: &[AuthEntry], family: Family, address: &[u8], display: u16) -> Option<Vec<u8>> {
        let number = display.to_string();
        entries
            .iter()
            .filter(|e| {
                let ef = Family::from(e.family);
                let addr_ok = ef == Family::WILD || family == Family::WILD || (ef == family && e.address == address);
                addr_ok && (e.number.is_empty() || e.number == number.as_bytes()) && e.name == MIT_MAGIC_COOKIE_1
            })
            .map(|e| e.data.clone())
            .next()
    }

    fn read_xauthority(path: &Path) -> Vec<AuthEntry> {
        let Ok(f) = std::fs::File::open(path) else { return Vec::new() };
        let mut buf = Vec::new();
        if f.take(MAX_XAUTH_BYTES).read_to_end(&mut buf).is_err() {
            return Vec::new();
        }
        parse_xauthority(&buf)
    }

    /// Connect to `display` with the cookie from `xauthority` (none: try without).
    pub fn connect(display: &str, xauthority: Option<&Path>) -> RpcResult<(RustConnection, usize)> {
        let parsed = parse_display(Some(display)).map_err(x11_err)?;
        let screen = usize::from(parsed.screen);
        let entries = xauthority.map(read_xauthority).unwrap_or_default();
        let mut last = None;
        for addr in parsed.connect_instruction() {
            match DefaultStream::connect(&addr) {
                Ok((stream, (family, address))) => {
                    let cookie = find_cookie(&entries, family, &address, parsed.display);
                    let (name, data) = match cookie {
                        Some(c) => (MIT_MAGIC_COOKIE_1.to_vec(), c),
                        None => (Vec::new(), Vec::new()),
                    };
                    let conn = RustConnection::connect_to_stream_with_auth_info(stream, screen, name, data)
                        .map_err(x11_err)?;
                    return Ok((conn, screen));
                }
                Err(e) => last = Some(e),
            }
        }
        Err(x11_err(last.map_or_else(|| "no address to try".to_owned(), |e| e.to_string())))
    }

    /// Take `CLIPBOARD` on `display` with `text` and serve it from a thread until another
    /// client takes it.
    pub fn own_clipboard(display: &str, xauthority: Option<&Path>, text: Vec<u8>) -> RpcResult<()> {
        let (conn, screen) = connect(display, xauthority)?;
        let atoms = Atoms::intern(&conn)?;
        let root = conn.setup().roots.get(screen).ok_or_else(|| x11_err("no such screen"))?.root;
        let win = conn.generate_id().map_err(x11_err)?;
        conn.create_window(
            0,
            win,
            root,
            -10,
            -10,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )
        .map_err(x11_err)?
        .check()
        .map_err(x11_err)?;
        // ICCCM: take the selection with a real server time, from a PropertyNotify.
        conn.change_property8(PropMode::APPEND, win, atoms.stamp, AtomEnum::STRING, &[]).map_err(x11_err)?;
        conn.flush().map_err(x11_err)?;
        let time = loop {
            match conn.wait_for_event().map_err(x11_err)? {
                Event::PropertyNotify(e) if e.window == win && e.atom == atoms.stamp => break e.time,
                _ => {}
            }
        };
        conn.change_window_attributes(win, &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT))
            .map_err(x11_err)?;
        conn.set_selection_owner(win, atoms.clipboard, time).map_err(x11_err)?;
        let owner = conn.get_selection_owner(atoms.clipboard).map_err(x11_err)?.reply().map_err(x11_err)?.owner;
        if owner != win {
            return Err(rpc_err(ErrorCode::Ebusy, "another client kept the clipboard"));
        }
        std::thread::Builder::new()
            .name("bathys-clipboard".into())
            .spawn(move || serve(conn, win, atoms, text, time))
            .map_err(|e| rpc_err(ErrorCode::Einternal, format!("cannot start the clipboard owner: {e}")))?;
        Ok(())
    }

    fn serve(conn: RustConnection, win: Window, atoms: Atoms, text: Vec<u8>, since: u32) {
        let latin1: Vec<u8> =
            String::from_utf8_lossy(&text).chars().map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?')).collect();
        loop {
            let Ok(ev) = conn.wait_for_event() else { return };
            let keep = match ev {
                Event::SelectionClear(e) if e.owner == win && e.selection == atoms.clipboard => false,
                Event::SelectionRequest(req) if req.owner == win && req.selection == atoms.clipboard => {
                    respond(&conn, &atoms, &text, &latin1, &req, since).is_ok()
                }
                _ => true,
            };
            if !keep {
                return;
            }
        }
    }

    fn respond(
        conn: &RustConnection,
        atoms: &Atoms,
        text: &[u8],
        latin1: &[u8],
        req: &SelectionRequestEvent,
        since: u32,
    ) -> Result<(), x11rb::errors::ConnectionError> {
        let prop = if req.property == x11rb::NONE { req.target } else { req.property };
        // ICCCM: refuse requests for times before we owned the selection (CurrentTime is 0).
        let in_time = req.time == x11rb::CURRENT_TIME || req.time >= since;
        let served = if !in_time {
            false
        } else if req.target == atoms.targets {
            let list = [atoms.targets, atoms.utf8, atoms.plain_utf8, AtomEnum::STRING.into(), atoms.text];
            conn.change_property32(PropMode::REPLACE, req.requestor, prop, AtomEnum::ATOM, &list)?;
            true
        } else if req.target == atoms.utf8 || req.target == atoms.plain_utf8 || req.target == atoms.text {
            let ty = if req.target == atoms.plain_utf8 { atoms.plain_utf8 } else { atoms.utf8 };
            conn.change_property8(PropMode::REPLACE, req.requestor, prop, ty, text)?;
            true
        } else if req.target == Atom::from(AtomEnum::STRING) {
            conn.change_property8(PropMode::REPLACE, req.requestor, prop, AtomEnum::STRING, latin1)?;
            true
        } else {
            false
        };
        let ev = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: req.time,
            requestor: req.requestor,
            selection: req.selection,
            target: req.target,
            property: if served { prop } else { x11rb::NONE },
        };
        conn.send_event(false, req.requestor, EventMask::NO_EVENT, ev)?;
        conn.flush()
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn xauthority_entries_parse_and_match() {
            // xauth -f f add :1 MIT-MAGIC-COOKIE-1 deadbeef (family LOCAL, address "host").
            let entry = |fam: u16, addr: &[u8], num: &[u8], name: &[u8], data: &[u8]| {
                let mut e = fam.to_be_bytes().to_vec();
                for x in [addr, num, name, data] {
                    e.extend_from_slice(&(x.len() as u16).to_be_bytes());
                    e.extend_from_slice(x);
                }
                e
            };
            let mut bytes = entry(256, b"other", b"1", MIT_MAGIC_COOKIE_1, b"no");
            bytes.extend(entry(256, b"host", b"1", MIT_MAGIC_COOKIE_1, &[0xde, 0xad]));
            bytes.extend(entry(65535, b"", b"", MIT_MAGIC_COOKIE_1, b"wild"));
            // A truncated trailing entry ends the list.
            bytes.extend_from_slice(&[0x01, 0x00, 0x00]);
            let es = parse_xauthority(&bytes);
            assert_eq!(es.len(), 3);
            assert_eq!(find_cookie(&es, Family::LOCAL, b"host", 1), Some(vec![0xde, 0xad]));
            assert_eq!(find_cookie(&es, Family::LOCAL, b"host", 2), Some(b"wild".to_vec()), "wildcard entry");
            assert_eq!(find_cookie(&es[..2], Family::LOCAL, b"host", 2), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::test_support::{call, Env};
    use crate::broker::UserActivation;
    use crate::types::Permission;
    use serde_json::json;

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.clip.test","name":"C","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["clipboard.write"]}"#;

    fn click() -> UserActivation {
        UserActivation::UiEvent { node_type: "button".into(), prop: "onClick".into() }
    }

    #[tokio::test(start_paused = true)]
    async fn writes_need_a_fresh_activation_and_respect_the_host_copy_lockout() {
        let env = Env::new();
        let c = env.call_ctx(M, &[Permission::ClipboardWrite]);
        let b = &env.ctx.svc().broker;
        b.record_activation(&c.plugin.id, click());
        tokio::time::advance(Duration::from_millis(2100)).await;
        let e = call(&env, &c, "clipboard.write", json!({"text": "late"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);

        b.record_activation(&c.plugin.id, click());
        call(&env, &c, "clipboard.write", json!({"text": "copied"})).await.unwrap();
        assert_eq!(env.clipboard.writes(), vec!["copied"]);

        b.note_host_copy();
        b.record_activation(&c.plugin.id, click());
        let e = call(&env, &c, "clipboard.write", json!({"text": "overwrite"})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm);
        // The refused call did not use up the activation; after 60 s writes work again.
        tokio::time::advance(Duration::from_secs(61)).await;
        b.record_activation(&c.plugin.id, click());
        call(&env, &c, "clipboard.write", json!({"text": "later"})).await.unwrap();
        assert_eq!(env.clipboard.writes(), vec!["copied", "later"]);

        b.record_activation(&c.plugin.id, click());
        let e = call(&env, &c, "clipboard.write", json!({"text": "x".repeat(64 * 1024 + 1)})).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Einval);
    }

    #[test]
    fn x11_backend_needs_a_gamescope_display() {
        let e = X11Clipboard.write_text("x", &[]).unwrap_err();
        assert_eq!(e.code, ErrorCode::Enotsup);
        assert!(e.message.contains("Game Mode"));
    }
}
