// SPDX-License-Identifier: GPL-2.0-or-later
//! The tester's Key test screen (SPEC §8.3, §10.1; D-KEY-TEST-APP). Kit v1's key-echo checks
//! (L1-1, L1-2) need a focused app that shows every key and button press it receives; Home with
//! `--tester` is that app, so there is no separate shortcut to add and remove.
//!
//! What it lists, while Home (or the overlay) has the keyboard focus and the screen is shown:
//! - keys: core X11 `KeyPress` and `KeyRelease` events of this window, with the keysym, read on
//!   an X connection of our own (X11 lets several clients select key events on one window, so
//!   winit's input is untouched). Modifiers and keys egui has no name for (`XF86Launch9`, the
//!   default chord key) show too, and so does the window gaining or losing the focus. Until that
//!   listener runs (headless tests, no X11), egui's key events stand in, named keys only.
//! - gamepad buttons: every gilrs button press and release, buttons Home does not use included.
//!
//! B still goes back, like on every screen (§6.6), so it leaves the screen.

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use bathys_system::gamescope::keysym::Keysym;
use x11rb::connection::Connection as _;
use x11rb::protocol::xproto::{ChangeWindowAttributesAux, ConnectionExt as _, EventMask, KeyButMask, NotifyDetail};
use x11rb::protocol::Event;

/// Entries kept in the list.
pub const LOG_MAX: usize = 200;

/// The chord shown when `overlay.chord` is not set: the first-run binding of SPEC §8.4.
pub const DEFAULT_CHORD: &str = "ctrl+shift+xf86launch9";

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A keyboard key (keysym).
    Key,
    /// A gamepad button.
    Button,
    /// The window gained (`pressed`) or lost the keyboard focus.
    Focus,
}

/// One event the screen lists.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyEvent {
    /// Key, button or focus.
    pub kind: Kind,
    /// Keysym or button name.
    pub name: String,
    /// Press (focus: gained) or release (focus: lost).
    pub pressed: bool,
    /// When it arrived.
    pub at: Instant,
}

impl KeyEvent {
    /// A key event now.
    pub fn key(name: impl Into<String>, pressed: bool) -> KeyEvent {
        KeyEvent { kind: Kind::Key, name: name.into(), pressed, at: Instant::now() }
    }

    /// A gamepad button event now.
    pub fn button(name: impl Into<String>, pressed: bool) -> KeyEvent {
        KeyEvent { kind: Kind::Button, name: name.into(), pressed, at: Instant::now() }
    }

    /// A focus change now.
    pub fn focus(gained: bool) -> KeyEvent {
        KeyEvent { kind: Kind::Focus, name: String::new(), pressed: gained, at: Instant::now() }
    }

    /// "Key press", "Button release", …
    pub fn what(&self) -> &'static str {
        match (self.kind, self.pressed) {
            (Kind::Key, true) => "Key press",
            (Kind::Key, false) => "Key release",
            (Kind::Button, true) => "Button press",
            (Kind::Button, false) => "Button release",
            (Kind::Focus, true) => "Got the keyboard focus",
            (Kind::Focus, false) => "Lost the keyboard focus",
        }
    }
}

/// The X11 key listener.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Listener {
    /// Not started (it starts when the screen first opens).
    #[default]
    NotStarted,
    /// Reading this window's key events.
    Running,
    /// Could not start (why); egui's key events stand in.
    Failed(String),
}

/// The screen's state: what arrived, counters, and the event channel.
#[derive(Debug)]
pub struct KeyTest {
    /// Newest first: (seconds since the list started, event).
    pub log: VecDeque<(f64, KeyEvent)>,
    /// Key presses.
    pub key_presses: u64,
    /// Key releases.
    pub key_releases: u64,
    /// Button presses.
    pub button_presses: u64,
    /// Button releases.
    pub button_releases: u64,
    /// Presses of the chord's key (its last token).
    pub chord_presses: u64,
    /// The X11 listener.
    pub listener: Listener,
    /// When the list started (first open, or Clear).
    origin: Option<Instant>,
    tx: Option<Sender<KeyEvent>>,
    rx: Option<Receiver<KeyEvent>>,
}

impl KeyTest {
    /// A screen fed by its own channel (`enabled`: the tester mode), else one that lists only
    /// egui's key events.
    pub fn new(enabled: bool) -> KeyTest {
        let (tx, rx) = if enabled {
            let (tx, rx) = mpsc::channel();
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        KeyTest {
            log: VecDeque::new(),
            key_presses: 0,
            key_releases: 0,
            button_presses: 0,
            button_releases: 0,
            chord_presses: 0,
            listener: Listener::NotStarted,
            origin: None,
            tx,
            rx,
        }
    }

    /// Where the gamepad thread and the X11 listener send events (`None` without `--tester`).
    pub fn sender(&self) -> Option<Sender<KeyEvent>> {
        self.tx.clone()
    }

    /// The screen was opened.
    pub fn opened(&mut self) {
        self.origin.get_or_insert_with(Instant::now);
    }

    /// Empty the list and the counters.
    pub fn clear(&mut self) {
        self.log.clear();
        self.key_presses = 0;
        self.key_releases = 0;
        self.button_presses = 0;
        self.button_releases = 0;
        self.chord_presses = 0;
        self.origin = Some(Instant::now());
    }

    /// Take what the threads sent; list it only while the screen is shown.
    pub fn drain(&mut self, shown: bool, chord_key: &str) {
        let Some(rx) = self.rx.take() else { return };
        while let Ok(e) = rx.try_recv() {
            if shown {
                self.record(e, chord_key);
            }
        }
        self.rx = Some(rx);
    }

    /// List one event and count it. `chord_key` is the keysym name of the chord's key
    /// (compared without case).
    pub fn record(&mut self, e: KeyEvent, chord_key: &str) {
        match (e.kind, e.pressed) {
            (Kind::Key, true) => {
                self.key_presses += 1;
                if e.name.eq_ignore_ascii_case(chord_key) {
                    self.chord_presses += 1;
                }
            }
            (Kind::Key, false) => self.key_releases += 1,
            (Kind::Button, true) => self.button_presses += 1,
            (Kind::Button, false) => self.button_releases += 1,
            (Kind::Focus, _) => {}
        }
        let origin = *self.origin.get_or_insert(e.at);
        let t = e.at.saturating_duration_since(origin).as_secs_f64();
        tracing::debug!("key test: {} {}", e.what(), e.name);
        self.log.push_front((t, e));
        self.log.truncate(LOG_MAX);
    }

    /// Does the X11 listener still have to be started (the screen is shown in tester mode)?
    pub fn wants_listener(&self, shown: bool) -> bool {
        shown && self.tx.is_some() && self.listener == Listener::NotStarted
    }

    /// Start the X11 listener on `window` (the app's own X11 window); `wake` repaints.
    pub fn start_listener(&mut self, window: Option<u32>, wake: impl Fn() + Send + 'static) {
        let Some(tx) = self.tx.clone() else { return };
        self.listener = match window.ok_or_else(|| "not an X11 window".to_owned()) {
            // `$DISPLAY`, the server winit opened the window on.
            Ok(w) => match spawn_x11_listener(None, w, tx, wake) {
                Ok(()) => Listener::Running,
                Err(e) => Listener::Failed(e),
            },
            Err(e) => Listener::Failed(e),
        };
        match &self.listener {
            Listener::Failed(e) => tracing::info!("key test: X11 key events unavailable ({e}); using egui's"),
            _ => tracing::info!("key test: reading this window's X11 key events"),
        }
    }

    /// Is the X11 listener running (egui's key events are then not listed)?
    pub fn x11(&self) -> bool {
        self.listener == Listener::Running
    }
}

/// The chord's tokens as key caps (`ctrl+shift+xf86launch9` → `Ctrl`, `Shift`, `XF86Launch9`).
pub fn chord_caps(chord: &str) -> Vec<String> {
    chord.split('+').filter(|t| !t.is_empty()).map(cap).collect()
}

/// The keysym name of the chord's key (its last token), as X11 names it.
pub fn chord_key(chord: &str) -> String {
    chord.rsplit('+').next().map(cap).unwrap_or_default()
}

/// One chord token as a person reads it: a modifier's name, else the keysym's X11 name.
fn cap(token: &str) -> String {
    match token.to_ascii_lowercase().as_str() {
        "ctrl" => return "Ctrl".into(),
        "shift" => return "Shift".into(),
        "alt" => return "Alt".into(),
        "super" => return "Super".into(),
        _ => {}
    }
    let mut upper_first = token.to_owned();
    if let Some(c) = upper_first.get_mut(..1) {
        c.make_ascii_uppercase();
    }
    let xf86 = token.get(..4).filter(|p| p.eq_ignore_ascii_case("xf86")).map(|_| {
        let mut rest = token[4..].to_owned();
        if let Some(c) = rest.get_mut(..1) {
            c.make_ascii_uppercase();
        }
        format!("XF86{rest}")
    });
    [Some(token.to_owned()), Some(upper_first), xf86]
        .into_iter()
        .flatten()
        .find_map(|n| Keysym::from_name(&n).and_then(Keysym::name))
        .map_or_else(|| token.to_owned(), str::to_owned)
}

/// A gilrs button as a person knows it (Steam Input's virtual pad has the Xbox layout); `code`
/// is the platform code (`Code::into_u32`), named for a button gilrs does not know.
pub fn pad_name(b: gilrs::Button, code: u32) -> String {
    use gilrs::Button as G;
    let n = match b {
        G::South => "A",
        G::East => "B",
        G::West => "X",
        G::North => "Y",
        G::C => "C",
        G::Z => "Z",
        G::LeftTrigger => "LB",
        G::RightTrigger => "RB",
        G::LeftTrigger2 => "LT",
        G::RightTrigger2 => "RT",
        G::Select => "View",
        G::Start => "Menu",
        G::Mode => "Guide",
        G::LeftThumb => "Left stick press",
        G::RightThumb => "Right stick press",
        G::DPadUp => "D-pad up",
        G::DPadDown => "D-pad down",
        G::DPadLeft => "D-pad left",
        G::DPadRight => "D-pad right",
        G::Unknown => return format!("Button code {code}"),
    };
    n.to_owned()
}

/// The keysyms of each keycode (core keyboard mapping).
struct KeyMap {
    min: u8,
    per: usize,
    syms: Vec<u32>,
}

impl KeyMap {
    fn load(conn: &impl x11rb::connection::Connection) -> Result<KeyMap, String> {
        let s = conn.setup();
        let (min, max) = (s.min_keycode, s.max_keycode);
        let r = conn
            .get_keyboard_mapping(min, max.saturating_sub(min).saturating_add(1))
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        Ok(KeyMap { min, per: usize::from(r.keysyms_per_keycode), syms: r.keysyms })
    }

    /// The keysym of `code`: the shifted one while Shift is held, if the key has one.
    fn name(&self, code: u8, state: KeyButMask) -> String {
        let base = usize::from(code.saturating_sub(self.min)) * self.per;
        let at = |i: usize| self.syms.get(base + i).copied().filter(|s| *s != 0 && i < self.per);
        let sym = if state.contains(KeyButMask::SHIFT) { at(1).or_else(|| at(0)) } else { at(0) };
        match sym {
            Some(s) => Keysym(s).to_string(),
            None => format!("keycode {code}"),
        }
    }
}

/// Read `window`'s key and focus events on a connection of our own to `display` (`None`:
/// `$DISPLAY`); each becomes a [`KeyEvent`] on `tx`, and `wake` repaints. The thread ends with
/// the window (or the app).
fn spawn_x11_listener(
    display: Option<&str>,
    window: u32,
    tx: Sender<KeyEvent>,
    wake: impl Fn() + Send + 'static,
) -> Result<(), String> {
    let (conn, _) = x11rb::connect(display).map_err(|e| e.to_string())?;
    let mut map = KeyMap::load(&conn)?;
    let mask = EventMask::KEY_PRESS | EventMask::KEY_RELEASE | EventMask::FOCUS_CHANGE;
    conn.change_window_attributes(window, &ChangeWindowAttributesAux::new().event_mask(mask))
        .map_err(|e| e.to_string())?
        .check()
        .map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("bathys-keytest".into())
        .spawn(move || {
            // Keycodes this window saw go down and not yet up.
            let mut down = std::collections::HashSet::new();
            // An event read ahead while looking at a KeyRelease.
            let mut next: Option<Event> = None;
            loop {
                let ev = match next.take().map_or_else(|| conn.wait_for_event(), Ok) {
                    Ok(ev) => ev,
                    Err(e) => {
                        tracing::info!("key test: X11 connection closed: {e}");
                        return;
                    }
                };
                let out = match ev {
                    // A press of a key that is already down is an autorepeat, not a press.
                    Event::KeyPress(e) => {
                        down.insert(e.detail).then(|| KeyEvent::key(map.name(e.detail, e.state), true))
                    }
                    Event::KeyRelease(e) => {
                        // A client without XKB's detectable autorepeat gets each repeat as a
                        // KeyRelease and a KeyPress with the same time, and servers send such a
                        // pair for some first presses too (Xvfb with XTest): that release is not
                        // the key going up. The pair is sent together; a few ms cover a split read.
                        next = (0..5).find_map(|i| {
                            if i > 0 {
                                std::thread::sleep(std::time::Duration::from_millis(2));
                            }
                            conn.poll_for_event().ok().flatten()
                        });
                        match &next {
                            Some(Event::KeyPress(p)) if p.detail == e.detail && p.time == e.time => None,
                            _ => {
                                down.remove(&e.detail);
                                Some(KeyEvent::key(map.name(e.detail, e.state), false))
                            }
                        }
                    }
                    // Pointer-only focus changes are not this window's. A key released while
                    // another window had the focus never reaches this one: forget what is down.
                    Event::FocusIn(e) if e.detail != NotifyDetail::POINTER => {
                        down.clear();
                        Some(KeyEvent::focus(true))
                    }
                    Event::FocusOut(e) if e.detail != NotifyDetail::POINTER => {
                        down.clear();
                        Some(KeyEvent::focus(false))
                    }
                    Event::MappingNotify(_) => {
                        // XTest clients may remap a spare keycode for each key they send.
                        if let Ok(m) = KeyMap::load(&conn) {
                            map = m;
                        }
                        None
                    }
                    _ => None,
                };
                if let Some(e) = out {
                    if tx.send(e).is_err() {
                        return;
                    }
                    wake();
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_show_as_key_caps_with_x11_names() {
        assert_eq!(chord_caps(DEFAULT_CHORD), ["Ctrl", "Shift", "XF86Launch9"]);
        assert_eq!(chord_key(DEFAULT_CHORD), "XF86Launch9");
        assert_eq!(chord_caps("f16"), ["F16"]);
        assert_eq!(chord_caps("ctrl+alt+super+shift+f5"), ["Ctrl", "Alt", "Super", "Shift", "F5"]);
        assert_eq!(chord_key("ctrl+k"), "k", "a letter keeps its keysym name");
        assert_eq!(chord_key("ctrl+0x1008ff49"), "XF86Launch9");
    }

    #[test]
    fn counters_and_list() {
        let mut k = KeyTest::new(true);
        k.opened();
        let tx = k.sender().unwrap();
        for e in [
            KeyEvent::key("XF86Launch9", true),
            KeyEvent::key("XF86Launch9", false),
            KeyEvent::key("xf86launch9", true),
            KeyEvent::button("A", true),
            KeyEvent::button("A", false),
            KeyEvent::focus(false),
        ] {
            tx.send(e).unwrap();
        }
        k.drain(false, "XF86Launch9");
        assert!(k.log.is_empty(), "nothing is listed while the screen is not shown");
        tx.send(KeyEvent::key("F13", true)).unwrap();
        tx.send(KeyEvent::key("XF86Launch9", true)).unwrap();
        tx.send(KeyEvent::button("Guide", true)).unwrap();
        tx.send(KeyEvent::focus(true)).unwrap();
        k.drain(true, "XF86Launch9");
        assert_eq!((k.key_presses, k.key_releases, k.button_presses, k.chord_presses), (2, 0, 1, 1));
        assert_eq!(k.log.len(), 4);
        assert_eq!(k.log[0].1.what(), "Got the keyboard focus", "newest first");
        assert_eq!(k.log[3].1.name, "F13");
        assert!(k.log.iter().all(|(t, _)| *t >= 0.0));
        for _ in 0..(LOG_MAX + 5) {
            k.record(KeyEvent::key("a", true), "XF86Launch9");
        }
        assert_eq!(k.log.len(), LOG_MAX);
        k.clear();
        assert!(k.log.is_empty() && k.key_presses == 0 && k.chord_presses == 0);
        assert!(KeyTest::new(false).sender().is_none());
    }

    /// Xvfb on a free display, stopped on drop (`None`: no Xvfb here).
    struct Xvfb(std::process::Child, String);

    impl Xvfb {
        fn start() -> Option<Xvfb> {
            use std::path::Path;
            for n in 300..400 {
                if Path::new(&format!("/tmp/.X11-unix/X{n}")).exists()
                    || Path::new(&format!("/tmp/.X{n}-lock")).exists()
                {
                    continue;
                }
                // `-noreset`: the server must not reset when the readiness probe disconnects.
                let child = std::process::Command::new("Xvfb")
                    .args([
                        format!(":{n}"),
                        "-screen".into(),
                        "0".into(),
                        "640x480x24".into(),
                        "-nolisten".into(),
                        "tcp".into(),
                        "-noreset".into(),
                    ])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .ok()?;
                let x = Xvfb(child, format!(":{n}"));
                let end = Instant::now() + std::time::Duration::from_secs(10);
                while Instant::now() < end {
                    if x11rb::connect(Some(&x.1)).is_ok() {
                        return Some(x);
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                return None;
            }
            None
        }
    }

    impl Drop for Xvfb {
        fn drop(&mut self) {
            // SIGTERM, so Xvfb removes its socket and lock file; SIGKILL only if it hangs.
            let _ = std::process::Command::new("kill").args(["-TERM", &self.0.id().to_string()]).status();
            let end = Instant::now() + std::time::Duration::from_secs(3);
            while Instant::now() < end {
                if matches!(self.0.try_wait(), Ok(Some(_))) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The X11 listener names each key of the window by its keysym, the shifted one with Shift,
    /// and ignores other windows' keys. A KeyRelease and KeyPress pair with one time (an
    /// autorepeat, or what Xvfb sends before an XTest key's first press) is not a release, and a
    /// repeat is not a press; a focus change forgets which keys are down.
    #[test]
    fn the_x11_listener_lists_the_windows_keysyms() {
        use x11rb::protocol::xproto::{
            CreateWindowAux, FocusInEvent, KeyPressEvent, NotifyMode, WindowClass, FOCUS_IN_EVENT, FOCUS_OUT_EVENT,
            KEY_PRESS_EVENT, KEY_RELEASE_EVENT,
        };
        let Some(x) = Xvfb::start() else {
            eprintln!("SKIP: no Xvfb");
            return;
        };
        let (conn, screen) = x11rb::connect(Some(&x.1)).unwrap();
        let root = conn.setup().roots[screen].root;
        let window = |conn: &x11rb::rust_connection::RustConnection| {
            let w = conn.generate_id().unwrap();
            conn.create_window(0, w, root, 0, 0, 100, 100, 0, WindowClass::INPUT_OUTPUT, 0, &CreateWindowAux::new())
                .unwrap();
            conn.map_window(w).unwrap();
            w
        };
        let (ours, other) = (window(&conn), window(&conn));
        conn.flush().unwrap();
        let (tx, rx) = mpsc::channel();
        spawn_x11_listener(Some(&x.1), ours, tx, || {}).unwrap();
        let map = KeyMap::load(&conn).unwrap();
        let code_of = |sym: u32| {
            (0..map.syms.len() / map.per)
                .find(|i| map.syms[i * map.per] == sym)
                .map(|i| map.min + u8::try_from(i).unwrap())
        };
        let a = code_of(0x61).expect("the keymap has `a`");
        let b = code_of(0x62).expect("the keymap has `b`");
        // Queued; `flush` sends what is queued at once (a pair arrives together, as from X).
        let send = |w: u32, code: u8, press: bool, state: KeyButMask, time: u32| {
            let ev = KeyPressEvent {
                response_type: if press { KEY_PRESS_EVENT } else { KEY_RELEASE_EVENT },
                detail: code,
                sequence: 0,
                time,
                root,
                event: w,
                child: x11rb::NONE,
                root_x: 0,
                root_y: 0,
                event_x: 1,
                event_y: 1,
                state,
                same_screen: true,
            };
            let mask = if press { EventMask::KEY_PRESS } else { EventMask::KEY_RELEASE };
            conn.send_event(false, w, mask, ev).unwrap();
        };
        let focus = |w: u32, gained: bool| {
            let ev = FocusInEvent {
                response_type: if gained { FOCUS_IN_EVENT } else { FOCUS_OUT_EVENT },
                detail: NotifyDetail::NONLINEAR,
                sequence: 0,
                event: w,
                mode: NotifyMode::NORMAL,
            };
            conn.send_event(false, w, EventMask::FOCUS_CHANGE, ev).unwrap();
        };
        let flush = || conn.flush().unwrap();
        let none = KeyButMask::default();
        send(other, a, true, none, 1);
        flush();
        send(ours, a, true, none, 10);
        flush();
        // Held: autorepeat pairs.
        for t in [20, 30] {
            send(ours, a, false, none, t);
            send(ours, a, true, none, t);
            flush();
        }
        send(ours, a, false, none, 40);
        flush();
        // A pair before the first press.
        send(ours, b, false, none, 50);
        send(ours, b, true, none, 50);
        flush();
        send(ours, b, false, none, 60);
        flush();
        send(ours, a, true, KeyButMask::SHIFT, 70);
        flush();
        // `A` is still down, but its release went elsewhere while this window lost the focus.
        focus(ours, false);
        flush();
        focus(ours, true);
        flush();
        send(ours, a, true, none, 80);
        flush();
        let mut want = vec![
            ("Key press", "a"),
            ("Key release", "a"),
            ("Key press", "b"),
            ("Key release", "b"),
            ("Key press", "A"),
            ("Lost the keyboard focus", ""),
            ("Got the keyboard focus", ""),
            ("Key press", "a"),
        ];
        if let Some(f13) = code_of(0xffca) {
            send(ours, f13, true, none, 90);
            flush();
            want.push(("Key press", "F13"));
        }
        let got: Vec<(&str, String)> = (0..want.len())
            .map(|_| rx.recv_timeout(std::time::Duration::from_secs(5)).expect("a key event"))
            .map(|e| (e.what(), e.name))
            .collect();
        let want: Vec<(&str, String)> = want.into_iter().map(|(w, n)| (w, n.to_owned())).collect();
        assert_eq!(got, want);
        assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "nothing from the other window");
    }

    #[test]
    fn pad_buttons_have_names() {
        assert_eq!(pad_name(gilrs::Button::Mode, 0), "Guide");
        assert_eq!(pad_name(gilrs::Button::South, 0), "A");
        assert_eq!(pad_name(gilrs::Button::Unknown, 708), "Button code 708");
    }
}
