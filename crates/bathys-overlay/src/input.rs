// SPDX-License-Identifier: GPL-2.0-or-later
//! Buttons and keys (SPEC §6.6, §8.3 Input).
//!
//! Every input source (keyboard through egui, gamepads through gilrs, mouse and touch through
//! egui's pointer) is turned into the same [`Button`] presses and releases. [`Repeater`] adds
//! the D-pad repeat (400 ms delay, then every 50 ms) on top, from explicit timestamps so it can
//! be tested without a clock. [`InputState`] turns presses into [`Action`]s for one frame.

use std::time::{Duration, Instant};

use eframe::egui;

/// Delay before a held direction repeats (§6.6).
pub const REPEAT_DELAY: Duration = Duration::from_millis(400);
/// Interval between repeats while held (§6.6).
pub const REPEAT_INTERVAL: Duration = Duration::from_millis(50);
/// Stick deflection that counts as a D-pad press.
pub const STICK_THRESHOLD: f32 = 0.55;
/// Deflection under which a stick direction is released again (hysteresis).
pub const STICK_RELEASE: f32 = 0.35;

/// A direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dir {
    /// Up.
    Up,
    /// Down.
    Down,
    /// Left.
    Left,
    /// Right.
    Right,
}

impl Dir {
    /// Is this left or right?
    pub fn horizontal(self) -> bool {
        matches!(self, Dir::Left | Dir::Right)
    }
}

/// A logical button (Steam Input's virtual pad uses the Xbox layout).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Button {
    /// D-pad / arrow keys / left stick.
    Dir(Dir),
    /// A / Enter: activate.
    A,
    /// B / Escape: back.
    B,
    /// X / key X: `actions.secondary`.
    X,
    /// Y / key Y: `actions.options` or `details`.
    Y,
    /// LB / Q: previous tab.
    Lb,
    /// RB / E: next tab.
    Rb,
}

impl Button {
    /// The name a person knows it by (the Tester's press list).
    pub fn label(self) -> &'static str {
        match self {
            Button::Dir(Dir::Up) => "Up",
            Button::Dir(Dir::Down) => "Down",
            Button::Dir(Dir::Left) => "Left",
            Button::Dir(Dir::Right) => "Right",
            Button::A => "A",
            Button::B => "B",
            Button::X => "X",
            Button::Y => "Y",
            Button::Lb => "LB",
            Button::Rb => "RB",
        }
    }
}

/// A press or release of a [`Button`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonEvent {
    /// Pressed.
    Pressed(Button),
    /// Released.
    Released(Button),
}

/// What one frame's input asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Move focus (or adjust a slider / step a gallery).
    Move(Dir),
    /// A.
    Activate,
    /// B.
    Back,
    /// X.
    Secondary,
    /// Y.
    Options,
    /// LB.
    TabPrev,
    /// RB.
    TabNext,
}

impl Action {
    fn from_button(b: Button) -> Action {
        match b {
            Button::Dir(d) => Action::Move(d),
            Button::A => Action::Activate,
            Button::B => Action::Back,
            Button::X => Action::Secondary,
            Button::Y => Action::Options,
            Button::Lb => Action::TabPrev,
            Button::Rb => Action::TabNext,
        }
    }
}

/// D-pad repeat: the first press fires at once, a held direction fires again after
/// [`REPEAT_DELAY`] and then every [`REPEAT_INTERVAL`]. Only the most recently pressed
/// direction repeats.
#[derive(Debug, Clone, Default)]
pub struct Repeater {
    held: Option<(Dir, Instant)>,
}

impl Repeater {
    /// A direction went down at `now`: fire it once now.
    pub fn press(&mut self, dir: Dir, now: Instant) -> Dir {
        self.held = Some((dir, now + REPEAT_DELAY));
        dir
    }

    /// A direction went up.
    pub fn release(&mut self, dir: Dir) {
        if self.held.is_some_and(|(d, _)| d == dir) {
            self.held = None;
        }
    }

    /// Release everything (focus left the window, a text field took the keyboard).
    pub fn clear(&mut self) {
        self.held = None;
    }

    /// Repeats due at `now` (several if frames were late, at most 20 to bound a stall).
    pub fn tick(&mut self, now: Instant) -> Vec<Dir> {
        let mut out = Vec::new();
        if let Some((dir, next)) = self.held.as_mut() {
            while *next <= now && out.len() < 20 {
                out.push(*dir);
                *next += REPEAT_INTERVAL;
            }
            if *next <= now {
                // Far behind (the app was stalled): skip ahead instead of firing a burst later.
                *next = now + REPEAT_INTERVAL;
            }
        }
        out
    }

    /// When the next repeat is due (to schedule a repaint).
    pub fn deadline(&self) -> Option<Instant> {
        self.held.map(|(_, t)| t)
    }
}

/// Collects button events from every source and yields the frame's [`Action`]s.
#[derive(Debug, Default)]
pub struct InputState {
    repeater: Repeater,
    queued: Vec<ButtonEvent>,
    /// Presses seen since start (the tester screen shows them; L1-13 counts presses).
    pub log: Vec<String>,
    /// Number of presses since start.
    pub presses: u64,
}

impl InputState {
    /// Queue an event from another source (gamepad thread).
    pub fn push(&mut self, e: ButtonEvent) {
        self.queued.push(e);
    }

    /// Release held directions.
    pub fn release_all(&mut self) {
        self.repeater.clear();
    }

    /// Turn queued events plus repeats into actions at `now`.
    pub fn actions(&mut self, now: Instant) -> Vec<Action> {
        let mut out = Vec::new();
        for e in std::mem::take(&mut self.queued) {
            match e {
                ButtonEvent::Pressed(b) => {
                    self.presses += 1;
                    self.log.push(b.label().to_owned());
                    if self.log.len() > 32 {
                        self.log.remove(0);
                    }
                    if let Button::Dir(d) = b {
                        out.push(Action::Move(self.repeater.press(d, now)));
                    } else {
                        out.push(Action::from_button(b));
                    }
                }
                ButtonEvent::Released(Button::Dir(d)) => self.repeater.release(d),
                ButtonEvent::Released(_) => {}
            }
        }
        out.extend(self.repeater.tick(now).into_iter().map(Action::Move));
        out
    }

    /// When the next repeat is due.
    pub fn deadline(&self) -> Option<Instant> {
        self.repeater.deadline()
    }
}

/// Map an egui key to a button (§6.6 keys). Letter keys count only while no text field has the
/// keyboard; the caller does not call this while one does.
pub fn key_button(key: egui::Key) -> Option<Button> {
    use egui::Key;
    Some(match key {
        Key::ArrowUp => Button::Dir(Dir::Up),
        Key::ArrowDown => Button::Dir(Dir::Down),
        Key::ArrowLeft => Button::Dir(Dir::Left),
        Key::ArrowRight => Button::Dir(Dir::Right),
        Key::Enter | Key::Space => Button::A,
        Key::Escape | Key::Backspace => Button::B,
        Key::X => Button::X,
        Key::Y => Button::Y,
        Key::Q => Button::Lb,
        Key::E => Button::Rb,
        _ => return None,
    })
}

/// Map a gilrs button to ours (Guide, Start and Select are host-reserved or unused).
pub fn pad_button(b: gilrs::Button) -> Option<Button> {
    use gilrs::Button as G;
    Some(match b {
        G::DPadUp => Button::Dir(Dir::Up),
        G::DPadDown => Button::Dir(Dir::Down),
        G::DPadLeft => Button::Dir(Dir::Left),
        G::DPadRight => Button::Dir(Dir::Right),
        G::South => Button::A,
        G::East => Button::B,
        G::West => Button::X,
        G::North => Button::Y,
        G::LeftTrigger => Button::Lb,
        G::RightTrigger => Button::Rb,
        _ => return None,
    })
}

/// Turns analog stick axes into direction presses with hysteresis.
#[derive(Debug, Default, Clone)]
pub struct StickState {
    x: Option<Dir>,
    y: Option<Dir>,
}

impl StickState {
    /// A new axis value; returns the button events it causes.
    pub fn axis(&mut self, horizontal: bool, value: f32) -> Vec<ButtonEvent> {
        let (slot, neg, pos) = if horizontal {
            (&mut self.x, Dir::Left, Dir::Right)
        } else {
            // gilrs: up is positive on LeftStickY.
            (&mut self.y, Dir::Down, Dir::Up)
        };
        let mut out = Vec::new();
        let want = if value >= STICK_THRESHOLD {
            Some(pos)
        } else if value <= -STICK_THRESHOLD {
            Some(neg)
        } else if value.abs() < STICK_RELEASE {
            None
        } else {
            *slot
        };
        if want != *slot {
            if let Some(d) = slot.take() {
                out.push(ButtonEvent::Released(Button::Dir(d)));
            }
            if let Some(d) = want {
                out.push(ButtonEvent::Pressed(Button::Dir(d)));
            }
            *slot = want;
        }
        out
    }
}

/// Steam's virtual controller (Steam Input).
const STEAM_VIRTUAL: (u16, u16) = (0x28de, 0x11ff);

/// The controllers to read, as SDL picks them: Steam Input presents a physical controller as its
/// virtual one, and for a program Steam starts it sets `SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD`
/// and lists the physical one in `SDL_GAMECONTROLLER_IGNORE_DEVICES` (or the only ones to read in
/// `..._EXCEPT`), so reading both would deliver every press twice. Without that hint (the
/// overlay, which hostd starts, or Home started by hand) the virtual one, which belongs to a
/// game, is left out. Each list is `0xVVVV/0xPPPP` pairs, or `@file` holding them.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PadFilter {
    steam_virtual: bool,
    ignore: Vec<(u16, u16)>,
    only: Option<Vec<(u16, u16)>>,
}

impl PadFilter {
    /// The filter of this process's environment.
    pub fn from_env() -> Self {
        let var = |name| {
            let v = std::env::var(name).ok()?;
            match v.strip_prefix('@') {
                Some(file) => std::fs::read_to_string(file).ok(),
                None => Some(v),
            }
        };
        // As SDL reads a boolean hint: empty is unset; "0…" and "false" are false; else true.
        let steam_virtual = std::env::var("SDL_GAMECONTROLLER_ALLOW_STEAM_VIRTUAL_GAMEPAD")
            .is_ok_and(|v| !v.is_empty() && !v.starts_with('0') && !v.eq_ignore_ascii_case("false"));
        Self {
            steam_virtual,
            ..Self::parse(
                var("SDL_GAMECONTROLLER_IGNORE_DEVICES").as_deref(),
                var("SDL_GAMECONTROLLER_IGNORE_DEVICES_EXCEPT").as_deref(),
            )
        }
    }

    /// From the two lists' text, without Steam's virtual controller.
    pub fn parse(ignore: Option<&str>, except: Option<&str>) -> Self {
        let hex = |s: &str| {
            let s = s.trim();
            u16::from_str_radix(s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s), 16).ok()
        };
        let list = |s: &str| -> Vec<(u16, u16)> {
            s.split(|c: char| c == ',' || c.is_whitespace())
                .filter_map(|p| {
                    let (v, d) = p.split_once('/')?;
                    Some((hex(v)?, hex(d)?))
                })
                .collect()
        };
        let only = except.map(list).filter(|l| !l.is_empty());
        Self { steam_virtual: false, ignore: ignore.map(list).unwrap_or_default(), only }
    }

    /// Whether to read the controller with these USB ids (`None` when gilrs has none).
    pub fn allows(&self, ids: Option<(u16, u16)>) -> bool {
        if ids == Some(STEAM_VIRTUAL) {
            return self.steam_virtual;
        }
        match (&self.only, ids) {
            (Some(only), Some(id)) => only.contains(&id),
            (Some(_), None) => false,
            (None, Some(id)) => !self.ignore.contains(&id),
            (None, None) => true,
        }
    }
}

/// Start the gamepad thread: gilrs events become [`ButtonEvent`]s on `tx`, and `wake` is called
/// after each batch so the UI repaints. With `raw` (the tester's Key test screen), every button
/// press and release, unmapped ones included, is also sent there by name. Returns `None` when
/// gilrs cannot start (no udev, no `/dev/input` access); keyboard and pointer still work.
pub fn spawn_gamepad_thread(
    tx: std::sync::mpsc::Sender<ButtonEvent>,
    raw: Option<std::sync::mpsc::Sender<crate::keytest::KeyEvent>>,
    wake: impl Fn() + Send + 'static,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name("bathys-gamepad".into())
        .spawn(move || {
            let mut gilrs = match gilrs::Gilrs::new() {
                Ok(g) => g,
                Err(e) => {
                    tracing::warn!("gamepad input unavailable: {e}");
                    return;
                }
            };
            let filter = PadFilter::from_env();
            tracing::info!("gamepad: {filter:04x?}");
            let say = |pad: gilrs::Gamepad<'_>| {
                let ids = pad.vendor_id().zip(pad.product_id());
                let used = if filter.allows(ids) { "reads" } else { "leaves out" };
                tracing::info!("gamepad: {used} {} ({ids:04x?})", pad.name());
            };
            gilrs.gamepads().for_each(|(_, pad)| say(pad));
            // One stick state per controller, so two controllers' sticks never mix.
            let mut sticks: std::collections::HashMap<gilrs::GamepadId, StickState> = Default::default();
            loop {
                let mut sent = false;
                while let Some(ev) = gilrs.next_event_blocking(Some(Duration::from_millis(500))) {
                    let pad = gilrs.gamepad(ev.id);
                    if ev.event == gilrs::EventType::Connected {
                        say(pad);
                    }
                    if !filter.allows(pad.vendor_id().zip(pad.product_id())) {
                        continue;
                    }
                    let stick = sticks.entry(ev.id).or_default();
                    if let Some(r) = &raw {
                        let named = match ev.event {
                            gilrs::EventType::ButtonPressed(b, c) => {
                                Some(crate::keytest::KeyEvent::button(crate::keytest::pad_name(b, c.into_u32()), true))
                            }
                            gilrs::EventType::ButtonReleased(b, c) => {
                                Some(crate::keytest::KeyEvent::button(crate::keytest::pad_name(b, c.into_u32()), false))
                            }
                            _ => None,
                        };
                        if let Some(e) = named {
                            // The screen may be gone; the pad still drives navigation.
                            let _ = r.send(e);
                            sent = true;
                        }
                    }
                    let events: Vec<ButtonEvent> = match ev.event {
                        gilrs::EventType::ButtonPressed(b, _) => {
                            pad_button(b).map(ButtonEvent::Pressed).into_iter().collect()
                        }
                        gilrs::EventType::ButtonReleased(b, _) => {
                            pad_button(b).map(ButtonEvent::Released).into_iter().collect()
                        }
                        gilrs::EventType::AxisChanged(gilrs::Axis::LeftStickX, v, _) => stick.axis(true, v),
                        gilrs::EventType::AxisChanged(gilrs::Axis::LeftStickY, v, _) => stick.axis(false, v),
                        // A pad that goes away holding a direction must not keep repeating it.
                        gilrs::EventType::Disconnected => {
                            sticks.remove(&ev.id);
                            [Dir::Up, Dir::Down, Dir::Left, Dir::Right]
                                .map(|d| ButtonEvent::Released(Button::Dir(d)))
                                .to_vec()
                        }
                        _ => Vec::new(),
                    };
                    for e in events {
                        if tx.send(e).is_err() {
                            return;
                        }
                        sent = true;
                    }
                    if sent {
                        break;
                    }
                }
                if sent {
                    wake();
                }
            }
        })
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_controllers_steam_lists_are_ignored() {
        // As Steam sets it for a game with Steam Input: the physical pads it presents as its
        // virtual one (28de:11ff) are listed, in either case and with spaces.
        let f = PadFilter::parse(Some("0x28de/0x1205, 0x0B05/0x1ABE,0x045e/0x028e"), None);
        assert!(!f.allows(Some((0x28de, 0x1205))) && !f.allows(Some((0x0b05, 0x1abe))));
        assert!(f.allows(Some((0x2dc8, 0x310b))) && f.allows(None));
        // Steam's virtual pad only with Steam's hint: without it (the overlay, Home by hand) it
        // belongs to a game; with it, whatever the lists say.
        assert!(!f.allows(Some(STEAM_VIRTUAL)) && !PadFilter::default().allows(Some(STEAM_VIRTUAL)));
        let steam = PadFilter { steam_virtual: true, ..PadFilter::parse(None, Some("0x045e/0x028e")) };
        assert!(steam.allows(Some(STEAM_VIRTUAL)) && !steam.allows(Some((0x2dc8, 0x310b))));
        // An @file may hold one pair per line.
        assert_eq!(
            PadFilter::parse(Some("0x28de/0x1205\n0x045e/0x028e\n"), None),
            PadFilter::parse(Some("0x28de/0x1205,0x045e/0x028e"), None)
        );
        // ..._EXCEPT: only those listed; a pad without ids is not one of them.
        let f = PadFilter::parse(Some("0x28de/0x1205"), Some("0x2dc8/0x310b"));
        assert!(f.allows(Some((0x2dc8, 0x310b))) && !f.allows(Some((0x045e, 0x028e))) && !f.allows(None));
        // Unset, empty or unreadable: every pad is read.
        for (i, e) in [(None, None), (Some(""), Some("")), (Some("junk,0x28de"), None)] {
            assert_eq!(PadFilter::parse(i, e), PadFilter::default());
            assert!(PadFilter::parse(i, e).allows(Some((0x28de, 0x1205))));
        }
    }

    #[test]
    fn repeat_timing_is_400_then_50() {
        let t0 = Instant::now();
        let mut r = Repeater::default();
        assert_eq!(r.press(Dir::Right, t0), Dir::Right);
        assert!(r.tick(t0 + Duration::from_millis(399)).is_empty());
        assert_eq!(r.tick(t0 + Duration::from_millis(400)), vec![Dir::Right]);
        assert!(r.tick(t0 + Duration::from_millis(449)).is_empty());
        assert_eq!(r.tick(t0 + Duration::from_millis(450)), vec![Dir::Right]);
        // A late frame catches up: 500, 550 and 600 are due at 600.
        assert_eq!(r.tick(t0 + Duration::from_millis(600)).len(), 3);
        assert_eq!(r.deadline(), Some(t0 + Duration::from_millis(650)));
        r.release(Dir::Right);
        assert!(r.tick(t0 + Duration::from_millis(2000)).is_empty());
        assert_eq!(r.deadline(), None);
    }

    #[test]
    fn only_latest_direction_repeats_and_release_of_other_is_ignored() {
        let t0 = Instant::now();
        let mut r = Repeater::default();
        r.press(Dir::Up, t0);
        r.press(Dir::Left, t0 + Duration::from_millis(100));
        r.release(Dir::Up);
        assert_eq!(r.tick(t0 + Duration::from_millis(500)), vec![Dir::Left]);
    }

    #[test]
    fn stall_does_not_cause_a_burst() {
        let t0 = Instant::now();
        let mut r = Repeater::default();
        r.press(Dir::Down, t0);
        let fired = r.tick(t0 + Duration::from_secs(30));
        assert_eq!(fired.len(), 20);
        assert!(r.deadline().unwrap() > t0 + Duration::from_secs(30));
    }

    #[test]
    fn input_state_maps_buttons_to_actions() {
        let t0 = Instant::now();
        let mut s = InputState::default();
        s.push(ButtonEvent::Pressed(Button::A));
        s.push(ButtonEvent::Pressed(Button::Dir(Dir::Down)));
        s.push(ButtonEvent::Pressed(Button::Lb));
        assert_eq!(s.actions(t0), vec![Action::Activate, Action::Move(Dir::Down), Action::TabPrev]);
        assert_eq!(s.presses, 3);
        assert_eq!(s.actions(t0 + REPEAT_DELAY), vec![Action::Move(Dir::Down)]);
        s.push(ButtonEvent::Released(Button::Dir(Dir::Down)));
        assert!(s.actions(t0 + Duration::from_secs(1)).is_empty());
    }

    #[test]
    fn stick_has_hysteresis() {
        let mut s = StickState::default();
        assert_eq!(s.axis(true, 0.6), vec![ButtonEvent::Pressed(Button::Dir(Dir::Right))]);
        assert!(s.axis(true, 0.45).is_empty(), "between release and press thresholds: held");
        assert_eq!(s.axis(true, 0.1), vec![ButtonEvent::Released(Button::Dir(Dir::Right))]);
        assert_eq!(s.axis(false, 0.9), vec![ButtonEvent::Pressed(Button::Dir(Dir::Up))], "positive Y is up in gilrs");
        assert_eq!(
            s.axis(false, -0.9),
            vec![ButtonEvent::Released(Button::Dir(Dir::Up)), ButtonEvent::Pressed(Button::Dir(Dir::Down))]
        );
    }

    #[test]
    fn key_and_pad_maps() {
        assert_eq!(key_button(egui::Key::Escape), Some(Button::B));
        assert_eq!(key_button(egui::Key::Q), Some(Button::Lb));
        assert_eq!(key_button(egui::Key::A), None, "letter A is not the A button");
        assert_eq!(pad_button(gilrs::Button::South), Some(Button::A));
        assert_eq!(pad_button(gilrs::Button::Mode), None, "Guide is host-reserved");
        assert_eq!(pad_button(gilrs::Button::LeftTrigger), Some(Button::Lb));
    }
}
