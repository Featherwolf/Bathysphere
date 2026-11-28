// SPDX-License-Identifier: GPL-2.0-or-later
//! Command line (SPEC §8.3). Home accepts no arguments other than `--mode home` and `--tester`
//! and ignores any others (Steam passes the shortcut's launch options, such as
//! `--bathys-shortcut=home`, and users may add their own). The overlay is started by hostd and
//! accepts a few more.

use std::ffi::OsString;

use crate::window::Slot;

/// Which window this process is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// The Home app, started by Steam as a non-Steam shortcut. The default (the
    /// `$prefix/bin/bathys-home` entry users add in desktop Steam passes nothing).
    #[default]
    Home,
    /// The gamescope overlay window, started by hostd.
    Overlay,
}

/// Parsed arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Args {
    /// Mode.
    pub mode: Mode,
    /// Tester screens (§10.1).
    pub tester: bool,
    /// Overlay: start unmapped (hostd pre-starts the overlay for a fast first show).
    pub start_hidden: bool,
    /// Overlay: gamescope slot.
    pub slot: Slot,
    /// Arguments ignored (logged once, never acted on).
    pub ignored: Vec<String>,
}

/// Parse arguments (without the program name).
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Args {
    let args: Vec<String> = args.into_iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let mut out = Args::default();
    let mut i = 0;
    // The mode decides which other arguments count, so find it first.
    let mut mode_seen = false;
    while i < args.len() {
        let a = &args[i];
        let val = |i: usize| args.get(i + 1).map(String::as_str);
        match a.as_str() {
            "--mode" if !mode_seen => {
                match val(i) {
                    Some("overlay") => out.mode = Mode::Overlay,
                    Some("home") => out.mode = Mode::Home,
                    Some(other) => out.ignored.push(format!("--mode {other}")),
                    None => out.ignored.push(a.clone()),
                }
                mode_seen = true;
                i += 2;
                continue;
            }
            s if s.starts_with("--mode=") && !mode_seen => {
                match &s[7..] {
                    "overlay" => out.mode = Mode::Overlay,
                    "home" => out.mode = Mode::Home,
                    _ => out.ignored.push(s.to_owned()),
                }
                mode_seen = true;
            }
            _ => {}
        }
        i += 1;
    }
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match (out.mode, a) {
            (_, "--mode") => i += 1,
            (_, s) if s.starts_with("--mode=") => {}
            (_, "--tester") => out.tester = true,
            (Mode::Overlay, "--start-hidden") => out.start_hidden = true,
            (Mode::Overlay, "--overlay-slot") => {
                match args.get(i + 1).map(String::as_str) {
                    Some("external") => out.slot = Slot::External,
                    Some("steam") => out.slot = Slot::Steam,
                    Some(other) => out.ignored.push(format!("--overlay-slot {other}")),
                    None => out.ignored.push(a.to_owned()),
                }
                i += 1;
            }
            (_, other) => out.ignored.push(other.to_owned()),
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(v: &[&str]) -> Args {
        parse(v.iter().map(OsString::from))
    }

    #[test]
    fn home_ignores_everything_but_tester() {
        let a = p(&["--mode", "home", "--bathys-shortcut=home", "--start-hidden", "%command%", "--tester"]);
        assert_eq!(a.mode, Mode::Home);
        assert!(a.tester);
        assert!(!a.start_hidden, "overlay-only flags do nothing in Home");
        assert_eq!(a.ignored, vec!["--bathys-shortcut=home", "--start-hidden", "%command%"]);
        assert_eq!(p(&[]).mode, Mode::Home);
        assert_eq!(p(&["--bathys-shortcut=home"]).mode, Mode::Home);
    }

    #[test]
    fn overlay_flags() {
        let a = p(&["--mode=overlay", "--start-hidden", "--overlay-slot", "external"]);
        assert_eq!(a.mode, Mode::Overlay);
        assert!(a.start_hidden);
        assert_eq!(a.slot, Slot::External);
        assert!(a.ignored.is_empty());
        let a = p(&["--overlay-slot", "external", "--mode", "overlay"]);
        assert_eq!(a.slot, Slot::External, "order does not matter");
        assert_eq!(p(&["--mode", "bogus"]).mode, Mode::Home);
    }
}
