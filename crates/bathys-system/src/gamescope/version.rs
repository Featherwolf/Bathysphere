// SPDX-License-Identifier: GPL-2.0-or-later
//! gamescope versions, and what each one does with action bindings and looks.
//!
//! # `no_block`: what the code does, not what the XML says
//!
//! `gamescope-action-binding.xml` documents `arm_flag.no_block` (0x2) as "don't block the
//! result of this shortcut being seen by the app and keep processing hotkeys", i.e. *without*
//! it the key is swallowed. The implementation (`GamescopeActionBinding.h`, `Execute()`)
//! returns `bBlockInput = !!(uArmFlags & GAMESCOPE_ACTION_BINDING_ARM_FLAG_NO_BLOCK)`, and the
//! caller (`wlserver_process_hotkeys`) stops processing *and* (since `c65bb24`) drops the key
//! only when `Execute()` returns true. Read from the tagged sources:
//!
//! | gamescope | `arm(0)` | `arm(NO_BLOCK)` | [`NoBlockSemantics`] |
//! |---|---|---|---|
//! | < 3.16.5 | – (protocol absent; first added in 3.16.5, 2025-05-05) | – | – |
//! | 3.16.5 – 3.16.11 | key reaches the app, later bindings still checked | key reaches the app, later bindings skipped | [`NeverBlocks`](NoBlockSemantics::NeverBlocks) |
//! | 3.16.12 (`c65bb24` "wlserver: Eat inputs from hotkeys", 2025-06-12) – 3.17.0 – master `eb458f7` | key reaches the app, later bindings checked | **key swallowed**, later bindings skipped | [`Inverted`](NoBlockSemantics::Inverted) |
//! | a future gamescope that fixes the inversion | key swallowed | key reaches the app | [`AsDocumented`](NoBlockSemantics::AsDocumented) |
//!
//! So on every released gamescope that can swallow a key, the client must arm **with**
//! `no_block` to swallow it, and without it to let it through. Only the key *press* is
//! swallowed: the release is matched against the remaining pressed set and still reaches
//! the app. No tag implements `AsDocumented`; it exists so a fix can be handled by adding
//! a row to [`NO_BLOCK_TABLE`].
//!
//! # Known trigger bugs, independent of `no_block`
//!
//! Two gamescope bugs make bindings miss triggers on some releases ([`HotkeyIssue`],
//! [`hotkey_issues`]):
//!
//! | gamescope | Issue | Fixed by |
//! |---|---|---|
//! | 3.16.5 – 3.16.7 | `wlserver_handle_key` (physical keyboards on the DRM backend, i.e. gaming mode) called `wlserver_process_hotkeys(keyboard, press, time)` with its arguments in the wrong order, so physical keys never matched. Keys arriving through libei (Steam's XTest output) or a nested backend go through `wlserver_key`, which was correct. | `806d93f` (3.16.8) |
//! | 3.16.5 – 3.16.25 | the pressed set was one static keysym set, resolved from the live xkb state on press *and* release. A modifier change between press and release, a volume/power key taking the bypass, or a VT switch with a key held left a phantom keysym in it; no exact-set trigger matched again until that keysym happened to be released. | `ca58c89`, `5fb8dce`, `fdcfecf` (3.16.26) |
//!
//! SteamOS 3.9's 3.16.30.2 has neither. Triggers are also matched on key *release*
//! against the remaining set (every tag), so a binding can fire again when an extra key
//! held on top of the chord is let go.
//!
//! # Knowing the version
//!
//! Wayland does not carry gamescope's version (both action-binding interfaces are v1 in
//! every tag). In order of preference:
//! 1. `gamescope --version` ([`detect_version`]; prints `gamescope version <git describe> (<compiler>)`,
//!    the describe string can be empty for builds from a tarball),
//! 2. the advertised `gamescope_control` global version, which went 3 → 4 in 3.16.5,
//!    5 in 3.16.13, 6 in 3.16.15, 7 in 3.16.29 (see [`no_block_decision`] for how v4, which
//!    spans 3.16.5–3.16.12, is handled),
//! 3. otherwise the newest behaviour (`Inverted`), flagged as untested.
//!
//! # Looks
//!
//! Two mechanisms, both checked in the sources of every tag from 3.16.1 to 3.17.0 and
//! master `eb458f7`:
//! - `gamescope_control.set_look(fd g22, fd pq, flags)` / `unset_look` (control v5, from
//!   3.16.13; gamescope advertises `feature_support(look = 6, version 1)`),
//! - root-window STRING atoms `GAMESCOPE_COLOR_LOOK_G22` / `GAMESCOPE_COLOR_LOOK_PQ` holding
//!   a `.cube` path (present in all those tags).
//!
//! "Tested" in this module means *verified against the gamescope source at that tag* and
//! exercised against this crate's protocol mock; nothing here has run against a real
//! gamescope on a device.

use std::cmp::Ordering;
use std::fmt;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// A gamescope version as printed by `gamescope --version` (`git describe --tags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GamescopeVersion {
    /// Major (3).
    pub major: u32,
    /// Minor (16, 17).
    pub minor: u32,
    /// Patch.
    pub patch: u32,
    /// Fourth component (`3.16.30.2` → 2), 0 if absent.
    pub extra: u32,
    /// Commits after the tag (`3.17.0-28-geb458f7` → 28), 0 for a tagged build.
    pub commits: u32,
}

impl GamescopeVersion {
    /// Construct `major.minor.patch`.
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        GamescopeVersion {
            major,
            minor,
            patch,
            extra: 0,
            commits: 0,
        }
    }

    const fn with_extra(mut self, extra: u32) -> Self {
        self.extra = extra;
        self
    }

    const fn with_commits(mut self, commits: u32) -> Self {
        self.commits = commits;
        self
    }

    fn key(&self) -> (u32, u32, u32, u32, u32) {
        (self.major, self.minor, self.patch, self.extra, self.commits)
    }

    /// Parse `3.16.30.2`, `3.17.0-28-geb458f7`, `3.17.0+`, `v3.16.5` and similar.
    pub fn parse(s: &str) -> Option<GamescopeVersion> {
        let s = s.trim().trim_start_matches('v');
        let (base, rest) = match s.find(|c: char| !(c.is_ascii_digit() || c == '.')) {
            Some(i) => (&s[..i], &s[i..]),
            None => (s, ""),
        };
        let nums: Vec<u32> = base
            .split('.')
            .map(|p| p.parse().ok())
            .collect::<Option<_>>()?;
        if nums.len() < 3 || nums.len() > 4 {
            return None;
        }
        let mut v = GamescopeVersion::new(nums[0], nums[1], nums[2]);
        if let Some(&e) = nums.get(3) {
            v.extra = e;
        }
        // git describe suffix: -<n>-g<hash>
        if let Some(r) = rest.strip_prefix('-') {
            if let Some((n, tail)) = r.split_once('-') {
                if tail.starts_with('g') {
                    v.commits = n.parse().unwrap_or(0);
                }
            }
        }
        Some(v)
    }
}

impl PartialOrd for GamescopeVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for GamescopeVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key().cmp(&other.key())
    }
}

impl fmt::Display for GamescopeVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if self.extra != 0 {
            write!(f, ".{}", self.extra)?;
        }
        if self.commits != 0 {
            write!(f, "+{}", self.commits)?;
        }
        Ok(())
    }
}

/// First release with `gamescope_action_binding`.
pub const ACTION_BINDING_SINCE: GamescopeVersion = GamescopeVersion::new(3, 16, 5);
/// First release whose hotkeys can swallow keys (`c65bb24`).
pub const KEY_EATING_SINCE: GamescopeVersion = GamescopeVersion::new(3, 16, 12);
/// First release with `gamescope_control.set_look` (control v5).
pub const CONTROL_LOOK_SINCE: GamescopeVersion = GamescopeVersion::new(3, 16, 13);
/// Newest source this crate was checked against: master `eb458f7` = 3.17.0-28.
pub const LAST_TESTED: GamescopeVersion = GamescopeVersion::new(3, 17, 0).with_commits(28);
/// The SteamOS 3.9 build tag (PKGBUILD `_srctag`).
pub const STEAMOS_3_9: GamescopeVersion = GamescopeVersion::new(3, 16, 30).with_extra(2);
/// Highest `gamescope_control` version checked (3.16.29 – `eb458f7`).
pub const LAST_TESTED_CONTROL_VERSION: u32 = 7;

/// How a gamescope build interprets `arm_flag.no_block`. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoBlockSemantics {
    /// 3.16.5–3.16.11: the key always reaches the app; `no_block` only stops later bindings
    /// from being checked.
    NeverBlocks,
    /// 3.16.12 onwards (through the newest tested source): `no_block` swallows the key press
    /// and stops later bindings; without it the key passes through. The XML says the opposite.
    Inverted,
    /// The XML's description: without `no_block` the key is swallowed. No release does this.
    AsDocumented,
}

/// Bits of `gamescope_action_binding.arm_flag`.
pub mod arm_flag {
    /// `one_shot` (0x1): disarm after the first trigger.
    pub const ONE_SHOT: u32 = 0x1;
    /// `no_block` (0x2): see [`super::NoBlockSemantics`].
    pub const NO_BLOCK: u32 = 0x2;
}

impl NoBlockSemantics {
    /// The `arm` flags that give the wanted behaviour.
    ///
    /// `block` = keep the key away from the focused app (and from later bindings).
    /// With [`NoBlockSemantics::NeverBlocks`] the key cannot be kept away; `block` then
    /// still sets `no_block`, which at least stops other bindings, and
    /// [`NoBlockSemantics::can_block`] reports `false`.
    pub fn arm_flags(self, block: bool, one_shot: bool) -> u32 {
        let no_block = match self {
            NoBlockSemantics::NeverBlocks | NoBlockSemantics::Inverted => block,
            NoBlockSemantics::AsDocumented => !block,
        };
        (if no_block { arm_flag::NO_BLOCK } else { 0 })
            | (if one_shot { arm_flag::ONE_SHOT } else { 0 })
    }

    /// Whether a binding can keep its key from reaching the app.
    pub fn can_block(self) -> bool {
        !matches!(self, NoBlockSemantics::NeverBlocks)
    }
}

/// One row of the version table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoBlockRow {
    /// First version (inclusive).
    pub from: GamescopeVersion,
    /// End (exclusive), `None` = open-ended.
    pub until: Option<GamescopeVersion>,
    /// Behaviour.
    pub semantics: NoBlockSemantics,
    /// Where this was read.
    pub evidence: &'static str,
}

/// The `no_block` version table, oldest first.
pub const NO_BLOCK_TABLE: &[NoBlockRow] = &[
    NoBlockRow {
        from: ACTION_BINDING_SINCE,
        until: Some(KEY_EATING_SINCE),
        semantics: NoBlockSemantics::NeverBlocks,
        evidence: "3.16.5..3.16.11: wlserver_process_hotkeys returns void; Execute() only ends the loop",
    },
    NoBlockRow {
        from: KEY_EATING_SINCE,
        until: None,
        semantics: NoBlockSemantics::Inverted,
        evidence: "c65bb24 (3.16.12) .. 3.17.0 .. eb458f7: bBlockInput = arm_flags & NO_BLOCK; key dropped when true",
    },
];

/// What decided the semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind", content = "value")]
pub enum DecisionBasis {
    /// `gamescope --version`.
    Version(GamescopeVersion),
    /// The advertised `gamescope_control` global version.
    ControlGlobal(u32),
    /// Nothing known; newest behaviour assumed.
    Assumed,
    /// Set explicitly by the caller.
    Override,
}

/// The `no_block` semantics to use, and how sure we are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoBlockDecision {
    /// Semantics to use for `arm` flags.
    pub semantics: NoBlockSemantics,
    /// What it is based on.
    pub basis: DecisionBasis,
    /// The basis lies inside the checked range (≤ [`LAST_TESTED`] / control ≤ 7).
    pub tested: bool,
    /// Swallowing keys works for sure (`false` when it does not, or cannot be known).
    pub blocking_certain: bool,
}

impl NoBlockDecision {
    /// Force a semantics (hostd setting or a device test result).
    pub fn overridden(semantics: NoBlockSemantics) -> Self {
        NoBlockDecision {
            semantics,
            basis: DecisionBasis::Override,
            tested: true,
            blocking_certain: semantics.can_block(),
        }
    }
}

/// A known gamescope bug that makes action bindings miss triggers (module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HotkeyIssue {
    /// 3.16.5–3.16.7: hotkeys typed on a physical keyboard in gaming mode never match
    /// (arguments swapped in `wlserver_handle_key`). libei/XTest input is unaffected.
    PhysicalKeyboardIgnored,
    /// 3.16.5–3.16.25: a phantom keysym can stay in the pressed set and block every
    /// binding until that keysym is released again (in practice often until gamescope restarts).
    PressedSetCanWedge,
}

impl HotkeyIssue {
    /// Every known issue.
    pub const ALL: [HotkeyIssue; 2] = [
        HotkeyIssue::PhysicalKeyboardIgnored,
        HotkeyIssue::PressedSetCanWedge,
    ];

    /// Affected releases: `[from, until)`.
    pub fn affected(self) -> (GamescopeVersion, GamescopeVersion) {
        match self {
            HotkeyIssue::PhysicalKeyboardIgnored => {
                (ACTION_BINDING_SINCE, GamescopeVersion::new(3, 16, 8))
            }
            HotkeyIssue::PressedSetCanWedge => {
                (ACTION_BINDING_SINCE, GamescopeVersion::new(3, 16, 26))
            }
        }
    }

    /// The upstream commits that fixed it.
    pub fn fixed_by(self) -> &'static str {
        match self {
            HotkeyIssue::PhysicalKeyboardIgnored => {
                "806d93f wlserver: fix hotkey processing being broken in gamemode"
            }
            HotkeyIssue::PressedSetCanWedge => {
                "ca58c89 track pressed hotkey keys by keycode; 5fb8dce drop forbidden keys on bypass; fdcfecf clear on session deactivate"
            }
        }
    }

    fn overlaps(self, from: GamescopeVersion, until: Option<GamescopeVersion>) -> bool {
        let (a, b) = self.affected();
        from < b && until.is_none_or(|u| a < u)
    }
}

/// Releases a `gamescope_control` global version was advertised by: `[from, until)`
/// (checked in every tag from 3.16.1 to 3.17.0 and master `eb458f7`).
fn control_version_range(control: u32) -> Option<(GamescopeVersion, Option<GamescopeVersion>)> {
    let v = GamescopeVersion::new;
    match control {
        4 => Some((v(3, 16, 5), Some(v(3, 16, 13)))),
        5 => Some((v(3, 16, 13), Some(v(3, 16, 15)))),
        6 => Some((v(3, 16, 15), Some(v(3, 16, 29)))),
        7 => Some((v(3, 16, 29), None)),
        _ => None,
    }
}

/// Known trigger bugs that may affect the running gamescope, from the same inputs as
/// [`no_block_decision`]. With a version, exact; with only the control global, every issue
/// whose range overlaps that global's releases (control 4 → both, 5 and 6 →
/// [`HotkeyIssue::PressedSetCanWedge`], 7 → none); with nothing known, none (the newest
/// behaviour is assumed, as for `no_block`).
pub fn hotkey_issues(
    version: Option<GamescopeVersion>,
    control_version: Option<u32>,
) -> Vec<HotkeyIssue> {
    let range = match (version, control_version) {
        (Some(v), _) => Some((v, Some(v.with_commits(v.commits + 1)))),
        (None, Some(c)) => control_version_range(c),
        (None, None) => None,
    };
    let Some((from, until)) = range else {
        return Vec::new();
    };
    HotkeyIssue::ALL
        .into_iter()
        .filter(|i| i.overlaps(from, until))
        .collect()
}

/// Look up `version` in [`NO_BLOCK_TABLE`]; `None` before the protocol existed.
pub fn semantics_for_version(version: GamescopeVersion) -> Option<NoBlockSemantics> {
    NO_BLOCK_TABLE
        .iter()
        .find(|r| version >= r.from && r.until.is_none_or(|u| version < u))
        .map(|r| r.semantics)
}

/// Decide the `no_block` semantics from what is known about the running gamescope.
///
/// - A known version uses the table (versions newer than [`LAST_TESTED`] get the newest
///   row, `tested: false`).
/// - Else the control global: `≥ 5` means ≥ 3.16.13 → `Inverted`. `4` spans 3.16.5–3.16.12:
///   the *flags* are the same for `NeverBlocks` and `Inverted` in both directions, so
///   `Inverted` is used and `blocking_certain` is `false`. `≤ 3` predates the protocol.
/// - Else `Inverted`, untested.
pub fn no_block_decision(
    version: Option<GamescopeVersion>,
    control_version: Option<u32>,
) -> NoBlockDecision {
    if let Some(v) = version {
        let semantics = semantics_for_version(v).unwrap_or(NoBlockSemantics::NeverBlocks);
        return NoBlockDecision {
            semantics,
            basis: DecisionBasis::Version(v),
            tested: v >= ACTION_BINDING_SINCE && v <= LAST_TESTED,
            blocking_certain: semantics.can_block(),
        };
    }
    if let Some(c) = control_version {
        let (semantics, certain) = match c {
            0..=3 => (NoBlockSemantics::NeverBlocks, false),
            4 => (NoBlockSemantics::Inverted, false),
            _ => (NoBlockSemantics::Inverted, true),
        };
        return NoBlockDecision {
            semantics,
            basis: DecisionBasis::ControlGlobal(c),
            tested: (4..=LAST_TESTED_CONTROL_VERSION).contains(&c),
            blocking_certain: certain,
        };
    }
    NoBlockDecision {
        semantics: NoBlockSemantics::Inverted,
        basis: DecisionBasis::Assumed,
        tested: false,
        blocking_certain: false,
    }
}

/// Extract the version from `gamescope --version` output (stdout or stderr; gamescope logs
/// `[gamescope] [Info]  console: gamescope version 3.16.30.2 (gcc 14.2.1)`).
pub fn parse_version_output(output: &str) -> Option<GamescopeVersion> {
    output.lines().find_map(|line| {
        let idx = line.find(" version ")?;
        let rest = line[idx + " version ".len()..].trim_start();
        GamescopeVersion::parse(rest.split_whitespace().next()?)
    })
}

/// Run `<binary> --version` (with a 3 s limit) and parse the result. `Ok(None)` when it ran
/// but printed no recognizable version (e.g. a tarball build with an empty describe string).
/// `binary` is normally `gamescope` (looked up in `PATH`).
pub async fn detect_version(binary: &Path) -> Result<Option<GamescopeVersion>> {
    let child = tokio::process::Command::new(binary)
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .output();
    let out = match tokio::time::timeout(Duration::from_secs(3), child).await {
        Ok(r) => r?,
        Err(_) => return Err(Error::Timeout(format!("{} --version", binary.display()))),
    };
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(parse_version_output(&text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parsing_and_order() {
        assert_eq!(GamescopeVersion::parse("3.16.30.2"), Some(STEAMOS_3_9));
        assert_eq!(
            GamescopeVersion::parse("3.17.0-28-geb458f7"),
            Some(LAST_TESTED)
        );
        assert_eq!(
            GamescopeVersion::parse("v3.16.5"),
            Some(ACTION_BINDING_SINCE)
        );
        assert_eq!(
            GamescopeVersion::parse("3.17.0+"),
            Some(GamescopeVersion::new(3, 17, 0))
        );
        assert_eq!(GamescopeVersion::parse("3.17"), None);
        assert_eq!(GamescopeVersion::parse("abc"), None);
        assert!(GamescopeVersion::new(3, 16, 11) < KEY_EATING_SINCE);
        assert!(STEAMOS_3_9 > GamescopeVersion::new(3, 16, 30));
        assert!(GamescopeVersion::new(3, 17, 0) < LAST_TESTED);
        assert_eq!(STEAMOS_3_9.to_string(), "3.16.30.2");
        assert_eq!(LAST_TESTED.to_string(), "3.17.0+28");
    }

    #[test]
    fn version_output() {
        let out = "[gamescope] [Info]  console: gamescope version 3.16.30.2 (gcc 14.2.1)\n";
        assert_eq!(parse_version_output(out), Some(STEAMOS_3_9));
        assert_eq!(
            parse_version_output("gamescope version 3.17.0-28-geb458f7+ (clang 19)"),
            Some(LAST_TESTED)
        );
        assert_eq!(
            parse_version_output("gamescope version  (gcc 14.2.1)"),
            None
        );
        assert_eq!(parse_version_output(""), None);
    }

    /// The `no_block` mapping per version (the core of SPEC §8.4 "both meanings handled").
    #[test]
    fn no_block_mapping() {
        use arm_flag::{NO_BLOCK, ONE_SHOT};
        // Inverted (3.16.12+): swallow = NO_BLOCK, pass through = 0.
        assert_eq!(NoBlockSemantics::Inverted.arm_flags(true, false), NO_BLOCK);
        assert_eq!(NoBlockSemantics::Inverted.arm_flags(false, false), 0);
        assert_eq!(
            NoBlockSemantics::Inverted.arm_flags(true, true),
            NO_BLOCK | ONE_SHOT
        );
        // As documented: swallow = 0, pass through = NO_BLOCK.
        assert_eq!(NoBlockSemantics::AsDocumented.arm_flags(true, false), 0);
        assert_eq!(
            NoBlockSemantics::AsDocumented.arm_flags(false, true),
            NO_BLOCK | ONE_SHOT
        );
        // Never blocks: same flags as Inverted, but blocking is not possible.
        assert_eq!(
            NoBlockSemantics::NeverBlocks.arm_flags(true, false),
            NO_BLOCK
        );
        assert!(!NoBlockSemantics::NeverBlocks.can_block());
        assert!(NoBlockSemantics::Inverted.can_block());

        assert_eq!(semantics_for_version(GamescopeVersion::new(3, 16, 4)), None);
        assert_eq!(
            semantics_for_version(GamescopeVersion::new(3, 16, 5)),
            Some(NoBlockSemantics::NeverBlocks)
        );
        assert_eq!(
            semantics_for_version(GamescopeVersion::new(3, 16, 11)),
            Some(NoBlockSemantics::NeverBlocks)
        );
        assert_eq!(
            semantics_for_version(GamescopeVersion::new(3, 16, 12)),
            Some(NoBlockSemantics::Inverted)
        );
        assert_eq!(
            semantics_for_version(STEAMOS_3_9),
            Some(NoBlockSemantics::Inverted)
        );
        assert_eq!(
            semantics_for_version(GamescopeVersion::new(3, 17, 0)),
            Some(NoBlockSemantics::Inverted)
        );
        assert_eq!(
            semantics_for_version(GamescopeVersion::new(4, 0, 0)),
            Some(NoBlockSemantics::Inverted)
        );
    }

    #[test]
    fn decisions() {
        let d = no_block_decision(Some(STEAMOS_3_9), Some(7));
        assert_eq!(
            (d.semantics, d.tested, d.blocking_certain),
            (NoBlockSemantics::Inverted, true, true)
        );
        assert_eq!(d.basis, DecisionBasis::Version(STEAMOS_3_9));

        let d = no_block_decision(Some(GamescopeVersion::new(3, 18, 0)), None);
        assert_eq!((d.semantics, d.tested), (NoBlockSemantics::Inverted, false));

        let d = no_block_decision(Some(GamescopeVersion::new(3, 16, 8)), None);
        assert_eq!(
            (d.semantics, d.tested, d.blocking_certain),
            (NoBlockSemantics::NeverBlocks, true, false)
        );

        let d = no_block_decision(None, Some(4));
        assert_eq!(
            (d.semantics, d.tested, d.blocking_certain),
            (NoBlockSemantics::Inverted, true, false)
        );
        let d = no_block_decision(None, Some(5));
        assert_eq!(
            (d.semantics, d.tested, d.blocking_certain),
            (NoBlockSemantics::Inverted, true, true)
        );
        let d = no_block_decision(None, Some(8));
        assert_eq!(
            (d.semantics, d.tested, d.blocking_certain),
            (NoBlockSemantics::Inverted, false, true)
        );
        let d = no_block_decision(None, None);
        assert_eq!((d.basis, d.tested), (DecisionBasis::Assumed, false));

        let d = NoBlockDecision::overridden(NoBlockSemantics::AsDocumented);
        assert_eq!(d.semantics.arm_flags(true, false), 0);
    }

    #[test]
    fn hotkey_issue_table() {
        use HotkeyIssue::*;
        let v = GamescopeVersion::new;
        assert_eq!(hotkey_issues(Some(v(3, 16, 4)), None), vec![]);
        assert_eq!(
            hotkey_issues(Some(v(3, 16, 5)), None),
            vec![PhysicalKeyboardIgnored, PressedSetCanWedge]
        );
        assert_eq!(
            hotkey_issues(Some(v(3, 16, 7).with_commits(3)), None),
            vec![PhysicalKeyboardIgnored, PressedSetCanWedge]
        );
        assert_eq!(
            hotkey_issues(Some(v(3, 16, 8)), None),
            vec![PressedSetCanWedge]
        );
        assert_eq!(
            hotkey_issues(Some(v(3, 16, 25).with_extra(1)), None),
            vec![PressedSetCanWedge]
        );
        assert_eq!(hotkey_issues(Some(v(3, 16, 26)), None), vec![]);
        assert_eq!(hotkey_issues(Some(STEAMOS_3_9), Some(4)), vec![]);
        // Control global only: ranges overlap.
        assert_eq!(
            hotkey_issues(None, Some(4)),
            vec![PhysicalKeyboardIgnored, PressedSetCanWedge]
        );
        assert_eq!(hotkey_issues(None, Some(5)), vec![PressedSetCanWedge]);
        assert_eq!(hotkey_issues(None, Some(6)), vec![PressedSetCanWedge]);
        assert_eq!(hotkey_issues(None, Some(7)), vec![]);
        assert_eq!(hotkey_issues(None, Some(3)), vec![]);
        assert_eq!(hotkey_issues(None, None), vec![]);
        assert!(PressedSetCanWedge.fixed_by().starts_with("ca58c89"));
        assert_eq!(
            serde_json::to_value(PressedSetCanWedge).unwrap(),
            serde_json::json!("pressedSetCanWedge")
        );
    }

    #[tokio::test]
    async fn detect_version_runs_the_binary() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("gamescope");
        std::fs::write(&fake, "#!/bin/sh\necho '[gamescope] [Info]  console: gamescope version 3.16.30.2 (gcc 14.2.1)' >&2\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(detect_version(&fake).await.unwrap(), Some(STEAMOS_3_9));
        assert!(detect_version(&dir.path().join("missing")).await.is_err());
    }
}
