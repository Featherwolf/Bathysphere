// SPDX-License-Identifier: GPL-2.0-or-later
//! Keysyms, modifiers and the trigger encoding of `gamescope_action_binding`.
//!
//! The protocol has no modifier argument. `add_keyboard_trigger` takes an array of
//! `xkb_keysym_t` (host-endian `u32`s), and gamescope fires a binding when the **set** of
//! currently pressed keysyms is *exactly equal* to a trigger's set
//! (`wlserver_process_hotkeys`: `setPressedKeySyms != keybind.setKeySyms`). Both sides are
//! normalized by `NormalizeKeysymForHotkey`: `xkb_keysym_to_upper`, then
//! `ISO_Left_Tab→Tab`, `ISO_Enter→Return`, `Meta_L/R→Super_L/R`, `ISO_Level3_Shift→Alt_R`.
//!
//! So "Ctrl+Shift+XF86Launch9" means "the set {Control_?, Shift_?, XF86Launch9}". Because
//! left and right modifiers are different keysyms, one binding gets one trigger per
//! left/right combination (2ⁿ triggers for n modifiers), and any of them fires it.
//!
//! The pressed keysym is resolved with the current keyboard state
//! (`xkb_state_key_get_one_sym`), so with Shift held a digit key reports its shifted symbol
//! (`1` becomes `exclam` on a US layout). Bind the symbol the layout produces.
//!
//! `XF86AudioRaiseVolume`, `XF86AudioLowerVolume` and `XF86PowerOff` are refused
//! ([`UNBINDABLE`]). On a physical keyboard gamescope sends them straight to Steam without
//! hotkey processing whenever Steam has an input surface (`forbidden_key` in
//! `wlserver_handle_key`), while the same keysyms arriving through libei (`wlserver_key`,
//! Steam's XTest output) do go through the matcher. A binding on them would therefore fire
//! for some sources and not others, and when it fires with blocking it would swallow volume
//! or power presses from the game; neither is something a chord should do.

use std::fmt;

use bitflags::bitflags;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// An X keysym (`xkb_keysym_t`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Keysym(pub u32);

macro_rules! keysyms {
    ($($konst:ident = $val:literal, $name:literal;)*) => {
        impl Keysym {
            $(
                #[doc = concat!("`", $name, "`")]
                pub const $konst: Keysym = Keysym($val);
            )*
        }
        const NAMED: &[(&str, u32)] = &[$(($name, $val),)*];
    };
}

keysyms! {
    SHIFT_L = 0xffe1, "Shift_L";
    SHIFT_R = 0xffe2, "Shift_R";
    CONTROL_L = 0xffe3, "Control_L";
    CONTROL_R = 0xffe4, "Control_R";
    META_L = 0xffe7, "Meta_L";
    META_R = 0xffe8, "Meta_R";
    ALT_L = 0xffe9, "Alt_L";
    ALT_R = 0xffea, "Alt_R";
    SUPER_L = 0xffeb, "Super_L";
    SUPER_R = 0xffec, "Super_R";
    ISO_LEVEL3_SHIFT = 0xfe03, "ISO_Level3_Shift";
    ISO_LEFT_TAB = 0xfe20, "ISO_Left_Tab";
    ISO_ENTER = 0xfe34, "ISO_Enter";
    BACKSPACE = 0xff08, "BackSpace";
    TAB = 0xff09, "Tab";
    RETURN = 0xff0d, "Return";
    PAUSE = 0xff13, "Pause";
    SCROLL_LOCK = 0xff14, "Scroll_Lock";
    ESCAPE = 0xff1b, "Escape";
    HOME = 0xff50, "Home";
    LEFT = 0xff51, "Left";
    UP = 0xff52, "Up";
    RIGHT = 0xff53, "Right";
    DOWN = 0xff54, "Down";
    PAGE_UP = 0xff55, "Prior";
    PAGE_DOWN = 0xff56, "Next";
    END = 0xff57, "End";
    PRINT = 0xff61, "Print";
    INSERT = 0xff63, "Insert";
    MENU = 0xff67, "Menu";
    DELETE = 0xffff, "Delete";
    SPACE = 0x0020, "space";
    F1 = 0xffbe, "F1";
    F2 = 0xffbf, "F2";
    F3 = 0xffc0, "F3";
    F4 = 0xffc1, "F4";
    F5 = 0xffc2, "F5";
    F6 = 0xffc3, "F6";
    F7 = 0xffc4, "F7";
    F8 = 0xffc5, "F8";
    F9 = 0xffc6, "F9";
    F10 = 0xffc7, "F10";
    F11 = 0xffc8, "F11";
    F12 = 0xffc9, "F12";
    F13 = 0xffca, "F13";
    F14 = 0xffcb, "F14";
    F15 = 0xffcc, "F15";
    F16 = 0xffcd, "F16";
    F17 = 0xffce, "F17";
    F18 = 0xffcf, "F18";
    F19 = 0xffd0, "F19";
    F20 = 0xffd1, "F20";
    F21 = 0xffd2, "F21";
    F22 = 0xffd3, "F22";
    F23 = 0xffd4, "F23";
    F24 = 0xffd5, "F24";
    XF86_AUDIO_LOWER_VOLUME = 0x1008ff11, "XF86AudioLowerVolume";
    XF86_AUDIO_MUTE = 0x1008ff12, "XF86AudioMute";
    XF86_AUDIO_RAISE_VOLUME = 0x1008ff13, "XF86AudioRaiseVolume";
    XF86_POWER_OFF = 0x1008ff2a, "XF86PowerOff";
    XF86_LAUNCH0 = 0x1008ff40, "XF86Launch0";
    XF86_LAUNCH1 = 0x1008ff41, "XF86Launch1";
    XF86_LAUNCH2 = 0x1008ff42, "XF86Launch2";
    XF86_LAUNCH3 = 0x1008ff43, "XF86Launch3";
    XF86_LAUNCH4 = 0x1008ff44, "XF86Launch4";
    XF86_LAUNCH5 = 0x1008ff45, "XF86Launch5";
    XF86_LAUNCH6 = 0x1008ff46, "XF86Launch6";
    XF86_LAUNCH7 = 0x1008ff47, "XF86Launch7";
    XF86_LAUNCH8 = 0x1008ff48, "XF86Launch8";
    XF86_LAUNCH9 = 0x1008ff49, "XF86Launch9";
    XF86_LAUNCH_A = 0x1008ff4a, "XF86LaunchA";
    XF86_LAUNCH_B = 0x1008ff4b, "XF86LaunchB";
    XF86_LAUNCH_C = 0x1008ff4c, "XF86LaunchC";
    XF86_LAUNCH_D = 0x1008ff4d, "XF86LaunchD";
    XF86_LAUNCH_E = 0x1008ff4e, "XF86LaunchE";
    XF86_LAUNCH_F = 0x1008ff4f, "XF86LaunchF";
    XF86_TOOLS = 0x1008ff81, "XF86Tools";
}

/// Keysyms [`keyboard_triggers`] refuses: gamescope bypasses the hotkey matcher for them on
/// physical keyboards (module docs).
pub const UNBINDABLE: [Keysym; 3] = [
    Keysym::XF86_AUDIO_LOWER_VOLUME,
    Keysym::XF86_AUDIO_RAISE_VOLUME,
    Keysym::XF86_POWER_OFF,
];

impl Keysym {
    /// Look up a keysym by xkb name (case-sensitive, e.g. `XF86Launch9`, `F16`, `Return`),
    /// a single character (`a`, `7`, `é`), or a hex value (`0x1008ff49`).
    /// The table covers modifiers, navigation keys, F1–F24 and the XF86 launch keys;
    /// anything else can be given as hex.
    pub fn from_name(name: &str) -> Option<Keysym> {
        if let Some(&(_, v)) = NAMED.iter().find(|(n, _)| *n == name) {
            return Some(Keysym(v));
        }
        if let Some(alias) = match name {
            "Page_Up" => Some(Keysym::PAGE_UP),
            "Page_Down" => Some(Keysym::PAGE_DOWN),
            "Enter" => Some(Keysym::RETURN),
            "Space" => Some(Keysym::SPACE),
            _ => None,
        } {
            return Some(alias);
        }
        if let Some(hex) = name.strip_prefix("0x").or_else(|| name.strip_prefix("0X")) {
            return u32::from_str_radix(hex, 16)
                .ok()
                .filter(|v| *v != 0)
                .map(Keysym);
        }
        let mut chars = name.chars();
        let c = chars.next()?;
        if chars.next().is_some() {
            return None;
        }
        Some(Keysym::from_char(c))
    }

    /// The keysym of a character: Latin-1 printable characters map to themselves,
    /// everything else to `0x01000000 + codepoint` (xkb's Unicode keysyms).
    ///
    /// Limitation: many non-Latin-1 characters also have a legacy keysym (`€` is
    /// `EuroSign` `0x20ac`, Cyrillic and Greek letters have `0x6xx`/`0x7xx` keysyms), and
    /// xkb layouts usually produce the legacy one. gamescope compares keysyms exactly and does
    /// not map between the two forms, so for such characters pass the keysym the layout
    /// emits as hex (`0x20ac`). Chords on F-keys or `XF86Launch*` (the SPEC default) are
    /// unaffected.
    pub fn from_char(c: char) -> Keysym {
        let cp = c as u32;
        if (0x20..=0x7e).contains(&cp) || (0xa0..=0xff).contains(&cp) {
            Keysym(cp)
        } else {
            Keysym(0x0100_0000 + cp)
        }
    }

    /// xkb name if it is in this module's table.
    pub fn name(self) -> Option<&'static str> {
        NAMED.iter().find(|(_, v)| *v == self.0).map(|(n, _)| *n)
    }

    /// gamescope's `NormalizeKeysymForHotkey` for the keysyms this crate can produce:
    /// upper-cases ASCII and Latin-1 letters, then applies gamescope's remapping table.
    /// (gamescope uses the full `xkb_keysym_to_upper`; it normalizes triggers again on its
    /// side, so the result on the wire is the same.)
    pub fn normalize(self) -> Keysym {
        let v = self.0;
        let upper = match v {
            0x61..=0x7a => v - 0x20,
            0xe0..=0xfe if v != 0xf7 => v - 0x20,
            _ => v,
        };
        let k = Keysym(upper);
        match k {
            Keysym::ISO_LEFT_TAB => Keysym::TAB,
            Keysym::ISO_ENTER => Keysym::RETURN,
            Keysym::META_L => Keysym::SUPER_L,
            Keysym::META_R => Keysym::SUPER_R,
            Keysym::ISO_LEVEL3_SHIFT => Keysym::ALT_R,
            other => other,
        }
    }
}

impl fmt::Display for Keysym {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(n) => f.write_str(n),
            None if (0x21..=0x7e).contains(&self.0) => write!(f, "{}", self.0 as u8 as char),
            None => write!(f, "{:#x}", self.0),
        }
    }
}

bitflags! {
    /// Modifiers of a binding. Each one adds its left or right keysym to the trigger set.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct Modifiers: u8 {
        /// `Control_L` / `Control_R`.
        const CTRL = 0b0001;
        /// `Shift_L` / `Shift_R`.
        const SHIFT = 0b0010;
        /// `Alt_L` / `Alt_R` (AltGr arrives as `ISO_Level3_Shift`, which gamescope maps to `Alt_R`).
        const ALT = 0b0100;
        /// `Super_L` / `Super_R` (`Meta_*` is mapped to `Super_*` by gamescope).
        const SUPER = 0b1000;
    }
}

impl Modifiers {
    fn variants(self) -> Vec<[Keysym; 2]> {
        let mut out = Vec::new();
        if self.contains(Modifiers::CTRL) {
            out.push([Keysym::CONTROL_L, Keysym::CONTROL_R]);
        }
        if self.contains(Modifiers::SHIFT) {
            out.push([Keysym::SHIFT_L, Keysym::SHIFT_R]);
        }
        if self.contains(Modifiers::ALT) {
            out.push([Keysym::ALT_L, Keysym::ALT_R]);
        }
        if self.contains(Modifiers::SUPER) {
            out.push([Keysym::SUPER_L, Keysym::SUPER_R]);
        }
        out
    }
}

/// Parse a chord such as `"Ctrl+Shift+XF86Launch9"`. Modifier names are case-insensitive
/// (`ctrl`/`control`, `shift`, `alt`, `super`/`meta`/`win`/`logo`); other parts are keysym
/// names per [`Keysym::from_name`]. `"+"` alone is the plus key.
pub fn parse_chord(chord: &str) -> Result<(Vec<Keysym>, Modifiers)> {
    let mut keys = Vec::new();
    let mut mods = Modifiers::empty();
    let parts: Vec<&str> = if chord == "+" {
        vec!["+"]
    } else {
        chord.split('+').collect()
    };
    for part in parts {
        let p = part.trim();
        if p.is_empty() {
            return Err(Error::invalid(format!("empty key in chord {chord:?}")));
        }
        let m = match p.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => Some(Modifiers::CTRL),
            "shift" => Some(Modifiers::SHIFT),
            "alt" => Some(Modifiers::ALT),
            "super" | "meta" | "win" | "logo" => Some(Modifiers::SUPER),
            _ => None,
        };
        match m {
            Some(m) => mods |= m,
            None => keys.push(
                Keysym::from_name(p)
                    .ok_or_else(|| Error::invalid(format!("unknown keysym {p:?}")))?,
            ),
        }
    }
    Ok((keys, mods))
}

/// All trigger sets for `keys` held together with `modifiers`: one set per left/right
/// combination of the modifiers, each normalized and deduplicated, in a stable order.
///
/// Errors with [`Error::InvalidArgument`] for an empty chord, a modifier keysym passed in
/// `keys` together with the same modifier flag, or a key gamescope never matches
/// ([`UNBINDABLE`]).
pub fn keyboard_triggers(keys: &[Keysym], modifiers: Modifiers) -> Result<Vec<Vec<Keysym>>> {
    if keys.is_empty() && modifiers.is_empty() {
        return Err(Error::invalid("a binding needs at least one key"));
    }
    if let Some(k) = keys.iter().find(|k| UNBINDABLE.contains(&k.normalize())) {
        return Err(Error::invalid(format!(
            "{k} bypasses gamescope's hotkey matcher on physical keyboards; not bindable"
        )));
    }
    let base: Vec<Keysym> = keys.iter().map(|k| k.normalize()).collect();
    let variants = modifiers.variants();
    for pair in &variants {
        if base.iter().any(|k| pair.contains(k)) {
            return Err(Error::invalid(format!(
                "{} given both as key and as modifier",
                pair[0]
            )));
        }
    }
    let mut out: Vec<Vec<Keysym>> = Vec::with_capacity(1 << variants.len());
    for mask in 0..(1u32 << variants.len()) {
        let mut set: Vec<Keysym> = variants
            .iter()
            .enumerate()
            .map(|(i, pair)| pair[((mask >> i) & 1) as usize])
            .chain(base.iter().copied())
            .collect();
        set.sort();
        set.dedup();
        if !out.contains(&set) {
            out.push(set);
        }
    }
    Ok(out)
}

/// The `add_keyboard_trigger` array argument: the keysyms as host-endian `u32`s, which is
/// how gamescope reads it (`reinterpret_cast<const xkb_keysym_t *>(array->data)`).
pub fn encode_trigger(keys: &[Keysym]) -> Vec<u8> {
    keys.iter().flat_map(|k| k.0.to_ne_bytes()).collect()
}

/// Inverse of [`encode_trigger`] (for tests and mock servers). Trailing bytes that do not
/// form a whole keysym are ignored, as gamescope does (`size / sizeof(xkb_keysym_t)`).
pub fn decode_trigger(bytes: &[u8]) -> Vec<Keysym> {
    bytes
        .chunks_exact(4)
        .map(|c| Keysym(u32::from_ne_bytes([c[0], c[1], c[2], c[3]])))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_chars() {
        assert_eq!(Keysym::from_name("XF86Launch9"), Some(Keysym(0x1008ff49)));
        assert_eq!(Keysym::from_name("F16"), Some(Keysym(0xffcd)));
        assert_eq!(Keysym::from_name("Page_Down"), Some(Keysym::PAGE_DOWN));
        assert_eq!(Keysym::from_name("a"), Some(Keysym(0x61)));
        assert_eq!(Keysym::from_name("é"), Some(Keysym(0xe9)));
        assert_eq!(Keysym::from_name("€"), Some(Keysym(0x0100_20ac)));
        assert_eq!(Keysym::from_name("0x1008FF49"), Some(Keysym::XF86_LAUNCH9));
        assert_eq!(Keysym::from_name("0x0"), None);
        assert_eq!(Keysym::from_name("NoSuchKey"), None);
        assert_eq!(Keysym::from_name(""), None);
        assert_eq!(Keysym::XF86_LAUNCH9.to_string(), "XF86Launch9");
        assert_eq!(Keysym(0x41).to_string(), "A");
        assert_eq!(Keysym(0x1234567).to_string(), "0x1234567");
    }

    #[test]
    fn normalization_matches_gamescope() {
        assert_eq!(Keysym(0x61).normalize(), Keysym(0x41)); // a -> A
        assert_eq!(Keysym(0xe9).normalize(), Keysym(0xc9)); // é -> É
        assert_eq!(Keysym(0xf7).normalize(), Keysym(0xf7)); // division sign has no case
        assert_eq!(Keysym::ISO_LEFT_TAB.normalize(), Keysym::TAB);
        assert_eq!(Keysym::ISO_ENTER.normalize(), Keysym::RETURN);
        assert_eq!(Keysym::META_L.normalize(), Keysym::SUPER_L);
        assert_eq!(Keysym::ISO_LEVEL3_SHIFT.normalize(), Keysym::ALT_R);
        assert_eq!(Keysym::XF86_LAUNCH9.normalize(), Keysym::XF86_LAUNCH9);
    }

    #[test]
    fn modifier_expansion() {
        // SPEC §8.4 default: XF86Launch9 with Ctrl+Shift -> 4 triggers.
        let t =
            keyboard_triggers(&[Keysym::XF86_LAUNCH9], Modifiers::CTRL | Modifiers::SHIFT).unwrap();
        assert_eq!(t.len(), 4);
        for set in &t {
            assert_eq!(set.len(), 3);
            assert!(set.contains(&Keysym::XF86_LAUNCH9));
            assert!(set.contains(&Keysym::CONTROL_L) || set.contains(&Keysym::CONTROL_R));
            assert!(set.contains(&Keysym::SHIFT_L) || set.contains(&Keysym::SHIFT_R));
        }
        assert_eq!(t[0], {
            let mut v = vec![Keysym::CONTROL_L, Keysym::SHIFT_L, Keysym::XF86_LAUNCH9];
            v.sort();
            v
        });
        // Distinct sets.
        let mut uniq = t.clone();
        uniq.dedup();
        assert_eq!(uniq.len(), 4);

        assert_eq!(
            keyboard_triggers(&[Keysym::F16], Modifiers::empty()).unwrap(),
            vec![vec![Keysym::F16]]
        );
        assert_eq!(keyboard_triggers(&[], Modifiers::all()).unwrap().len(), 16);
        // Lower-case letters collapse to the upper-case set.
        assert_eq!(
            keyboard_triggers(&[Keysym(0x61), Keysym(0x41)], Modifiers::empty()).unwrap(),
            vec![vec![Keysym(0x41)]]
        );
    }

    #[test]
    fn refused_triggers() {
        assert_eq!(
            keyboard_triggers(&[], Modifiers::empty())
                .unwrap_err()
                .code(),
            "EINVAL"
        );
        assert_eq!(
            keyboard_triggers(&[Keysym::XF86_AUDIO_RAISE_VOLUME], Modifiers::empty())
                .unwrap_err()
                .code(),
            "EINVAL"
        );
        assert_eq!(
            keyboard_triggers(&[Keysym::XF86_POWER_OFF], Modifiers::CTRL)
                .unwrap_err()
                .code(),
            "EINVAL"
        );
        assert_eq!(
            keyboard_triggers(&[Keysym::CONTROL_R], Modifiers::CTRL)
                .unwrap_err()
                .code(),
            "EINVAL"
        );
        assert_eq!(
            keyboard_triggers(&[Keysym::META_L], Modifiers::SUPER)
                .unwrap_err()
                .code(),
            "EINVAL"
        );
    }

    #[test]
    fn chord_parsing() {
        let (k, m) = parse_chord("Ctrl+Shift+XF86Launch9").unwrap();
        assert_eq!(
            (k, m),
            (
                vec![Keysym::XF86_LAUNCH9],
                Modifiers::CTRL | Modifiers::SHIFT
            )
        );
        let (k, m) = parse_chord("super + F16").unwrap();
        assert_eq!((k, m), (vec![Keysym::F16], Modifiers::SUPER));
        assert_eq!(parse_chord("+").unwrap().0, vec![Keysym(0x2b)]);
        assert!(parse_chord("Ctrl++").is_err());
        assert!(parse_chord("Ctrl+Bogus").is_err());
    }

    #[test]
    fn wire_encoding() {
        let keys = [Keysym::CONTROL_L, Keysym::XF86_LAUNCH9];
        let bytes = encode_trigger(&keys);
        assert_eq!(bytes.len(), 8);
        assert_eq!(&bytes[..4], &0xffe3u32.to_ne_bytes());
        assert_eq!(&bytes[4..], &0x1008ff49u32.to_ne_bytes());
        assert_eq!(decode_trigger(&bytes), keys);
        assert_eq!(decode_trigger(&bytes[..7]), vec![Keysym::CONTROL_L]);
    }
}
