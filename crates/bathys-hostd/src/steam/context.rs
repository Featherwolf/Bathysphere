// SPDX-License-Identifier: GPL-2.0-or-later
//! Steam context (§5.2): the running apps, the `{appid?}` focus ctx and the app events.
//!
//! [`Tracker`] holds the running set in start order. Its source is the shim's game-session
//! notifications while the shim is healthy (L2), else the L0 running-app scan (`/proc`, every
//! second, so events arrive within 2 s). When L2 becomes active the L0 scan seeds the set (Steam
//! only notifies changes); when it goes away the next scan reconciles. Home's shortcut is never
//! in the set (§8.3), so "the running game" while Home has focus is the newest one that is not
//! Home, which is the one that ran before Home.
//!
//! The game page on screen (the last `gamePage.opened`) comes first in the focus ctx. It ends
//! when the route leaves that page (the host-internal `gamePage.closed {appid}`, §7.1), on the
//! next app start or stop, on `steam.suspend`, or with the loss of the shim.

use std::collections::BTreeMap;
use std::time::Duration;

use async_trait::async_trait;

use crate::steam::apps::HomeIds;
use crate::types::{AppId, FocusCtx};

/// gamescope's focused Steam app (the last fallback of `steam.apps.current`, §5.3).
#[async_trait]
pub trait FocusSource: Send + Sync + std::fmt::Debug {
    /// The focused app id on `display`, if gamescope reports one.
    async fn focused_app(&self, display: Option<String>) -> Option<u32>;
}

/// Reads `GAMESCOPE_FOCUSED_APP` from gamescope's root window (bathys-system).
#[derive(Debug, Clone, Copy)]
pub struct GamescopeFocus;

#[async_trait]
impl FocusSource for GamescopeFocus {
    async fn focused_app(&self, display: Option<String>) -> Option<u32> {
        let display = display?;
        let r = bathys_system::gamescope::x11::with_x11(Some(display), Duration::from_millis(500), |x| x.root_state())
            .await;
        r.ok().and_then(|s| s.focused_app).filter(|&a| a != 0)
    }
}

/// No gamescope (tests, Desktop Mode).
#[derive(Debug, Clone, Copy)]
pub struct NoFocus;

#[async_trait]
impl FocusSource for NoFocus {
    async fn focused_app(&self, _display: Option<String>) -> Option<u32> {
        None
    }
}

/// A fixed answer (tests).
#[derive(Debug, Clone, Copy)]
pub struct FixedFocus(pub Option<u32>);

#[async_trait]
impl FocusSource for FixedFocus {
    async fn focused_app(&self, _display: Option<String>) -> Option<u32> {
        self.0
    }
}

/// A change of the running set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// `app.started`.
    Started(AppId),
    /// `app.stopped`.
    Stopped(AppId),
}

/// Where the running set comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The L0 `/proc` scan.
    L0,
    /// The shim's game-session notifications.
    L2,
}

/// Running apps and focus.
#[derive(Debug, Clone)]
pub struct Tracker {
    running: BTreeMap<u32, u64>,
    seq: u64,
    source: Source,
    game_page: Option<u32>,
}

impl Default for Tracker {
    fn default() -> Self {
        Tracker { running: BTreeMap::new(), seq: 0, source: Source::L0, game_page: None }
    }
}

impl Tracker {
    /// The current source.
    pub fn source(&self) -> Source {
        self.source
    }

    fn add(&mut self, appid: u32) -> bool {
        if self.running.contains_key(&appid) {
            return false;
        }
        self.seq += 1;
        self.running.insert(appid, self.seq);
        true
    }

    /// Apply an L0 scan: `(appid, start time)` of every running app. Ignored while L2 is the
    /// source. Home is filtered out. Returns the changes (stops first, then starts, oldest
    /// first).
    pub fn apply_scan(&mut self, scan: &[(u32, u64)], home: &HomeIds) -> Vec<Change> {
        if self.source == Source::L2 {
            return Vec::new();
        }
        self.reconcile(scan, home)
    }

    fn reconcile(&mut self, scan: &[(u32, u64)], home: &HomeIds) -> Vec<Change> {
        let mut changes = Vec::new();
        let now: BTreeMap<u32, u64> = scan.iter().filter(|(a, _)| *a != 0 && !home.is_home(*a)).copied().collect();
        let gone: Vec<u32> = self.running.keys().filter(|a| !now.contains_key(a)).copied().collect();
        for a in gone {
            self.running.remove(&a);
            changes.push(Change::Stopped(AppId(a)));
        }
        let mut new: Vec<(u32, u64)> = now.into_iter().filter(|(a, _)| !self.running.contains_key(a)).collect();
        new.sort_by_key(|(a, t)| (*t, *a));
        for (a, _) in new {
            self.add(a);
            changes.push(Change::Started(AppId(a)));
        }
        if !changes.is_empty() {
            self.game_page = None;
        }
        changes
    }

    /// Switch the source. Turning L2 on seeds the set from `scan` (the changes it implies are
    /// returned); turning it off keeps the set until the next L0 scan reconciles it.
    pub fn set_source(&mut self, source: Source, scan: &[(u32, u64)], home: &HomeIds) -> Vec<Change> {
        if source == self.source {
            return Vec::new();
        }
        self.source = source;
        match source {
            Source::L2 => self.reconcile(scan, home),
            Source::L0 => {
                self.game_page = None;
                Vec::new()
            }
        }
    }

    /// An L2 `app.started`.
    pub fn l2_started(&mut self, appid: u32, home: &HomeIds) -> Option<Change> {
        if self.source != Source::L2 || appid == 0 || home.is_home(appid) || !self.add(appid) {
            return None;
        }
        self.game_page = None;
        Some(Change::Started(AppId(appid)))
    }

    /// An L2 `app.stopped`.
    pub fn l2_stopped(&mut self, appid: u32) -> Option<Change> {
        if self.source != Source::L2 || self.running.remove(&appid).is_none() {
            return None;
        }
        self.game_page = None;
        Some(Change::Stopped(AppId(appid)))
    }

    /// Home's ids changed: drop them from the set (they were never a game).
    pub fn forget_home(&mut self, home: &HomeIds) -> bool {
        let before = self.running.len();
        self.running.retain(|a, _| !home.is_home(*a));
        if self.game_page.is_some_and(|g| home.is_home(g)) {
            self.game_page = None;
        }
        before != self.running.len()
    }

    /// A game page was opened (L2 route).
    pub fn game_page_opened(&mut self, appid: u32, home: &HomeIds) -> bool {
        if appid == 0 || home.is_home(appid) {
            return false;
        }
        self.game_page = Some(appid);
        true
    }

    /// The route left the game page of `appid` (L2 `gamePage.closed`): the page focus ends if it
    /// is that page. Returns whether it ended.
    pub fn game_page_closed(&mut self, appid: u32) -> bool {
        if self.source != Source::L2 || appid == 0 || self.game_page != Some(appid) {
            return false;
        }
        self.game_page = None;
        true
    }

    /// The page focus ends (Steam suspends, the shim is gone).
    pub fn clear_game_page(&mut self) {
        self.game_page = None;
    }

    /// Running apps, sorted by appid.
    pub fn running(&self) -> Vec<AppId> {
        self.running.keys().map(|a| AppId(*a)).collect()
    }

    /// Is `appid` running?
    pub fn is_running(&self, appid: u32) -> bool {
        self.running.contains_key(&appid)
    }

    /// The most recently started running app.
    pub fn newest(&self) -> Option<AppId> {
        self.running.iter().max_by_key(|(_, s)| **s).map(|(a, _)| AppId(*a))
    }

    /// The `{appid?}` ctx: the game page on screen, else the newest running app.
    pub fn focus(&self) -> FocusCtx {
        FocusCtx { appid: self.game_page.map(AppId).or_else(|| self.newest()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn home(ids: &[u32]) -> HomeIds {
        HomeIds(ids.iter().copied().collect())
    }

    #[test]
    fn l0_scan_events_and_focus() {
        let mut t = Tracker::default();
        let h = home(&[0x8000_0001]);
        assert_eq!(t.apply_scan(&[(620, 10), (0x8000_0001, 5)], &h), vec![Change::Started(AppId(620))]);
        assert_eq!(t.focus().appid, Some(AppId(620)));
        // Home started after the game: the game is still the focus (the one before Home).
        assert!(t.apply_scan(&[(620, 10), (0x8000_0001, 50)], &h).is_empty());
        assert_eq!(t.focus().appid, Some(AppId(620)));
        // A second game started later becomes the focus; its stop gives the focus back.
        assert_eq!(t.apply_scan(&[(620, 10), (70, 60)], &h), vec![Change::Started(AppId(70))]);
        assert_eq!(t.focus().appid, Some(AppId(70)));
        assert_eq!(t.running(), vec![AppId(70), AppId(620)]);
        assert_eq!(t.apply_scan(&[(620, 10)], &h), vec![Change::Stopped(AppId(70))]);
        assert_eq!(t.focus().appid, Some(AppId(620)));
        assert_eq!(t.apply_scan(&[], &h), vec![Change::Stopped(AppId(620))]);
        assert_eq!(t.focus().appid, None);
    }

    #[test]
    fn l2_source_and_game_page() {
        let mut t = Tracker::default();
        let h = home(&[]);
        assert_eq!(t.set_source(Source::L2, &[(620, 1)], &h), vec![Change::Started(AppId(620))]);
        // L0 scans are ignored while L2 is the source.
        assert!(t.apply_scan(&[], &h).is_empty());
        assert!(t.is_running(620));
        assert!(t.game_page_opened(440, &h));
        assert_eq!(t.focus().appid, Some(AppId(440)));
        assert_eq!(t.l2_started(70, &h), Some(Change::Started(AppId(70))));
        assert_eq!(t.focus().appid, Some(AppId(70)), "an app start ends the page focus");
        assert_eq!(t.l2_started(70, &h), None, "duplicates are not events");
        assert_eq!(t.l2_stopped(70), Some(Change::Stopped(AppId(70))));
        assert_eq!(t.l2_stopped(70), None);
        // Back to L0: the next scan reconciles.
        assert!(t.set_source(Source::L0, &[], &h).is_empty());
        assert_eq!(t.apply_scan(&[], &h), vec![Change::Stopped(AppId(620))]);
        // L2 notifications are ignored while L0 is the source.
        assert_eq!(t.l2_started(5, &h), None);
    }

    #[test]
    fn leaving_the_game_page_ends_its_focus() {
        let mut t = Tracker::default();
        let h = home(&[]);
        t.set_source(Source::L2, &[(620, 1)], &h);
        assert!(t.game_page_opened(440, &h));
        assert_eq!(t.focus().appid, Some(AppId(440)));
        // Another page's close (out of order) and appid 0 change nothing.
        assert!(!t.game_page_closed(570));
        assert!(!t.game_page_closed(0));
        assert_eq!(t.focus().appid, Some(AppId(440)));
        // The route left 440: the focus is the running game again (Quick Access "This game").
        assert!(t.game_page_closed(440));
        assert_eq!(t.focus().appid, Some(AppId(620)));
        assert!(!t.game_page_closed(440), "once");
        // Straight to another page: closed for the old one, then opened for the new one.
        assert!(t.game_page_opened(440, &h));
        assert!(t.game_page_closed(440));
        assert!(t.game_page_opened(570, &h));
        assert_eq!(t.focus().appid, Some(AppId(570)));
        // Only while L2 is the source.
        t.set_source(Source::L0, &[], &h);
        assert!(!t.game_page_closed(570));
    }

    #[test]
    fn home_is_never_running() {
        let mut t = Tracker::default();
        assert_eq!(t.set_source(Source::L2, &[], &home(&[])), vec![]);
        assert_eq!(t.l2_started(9, &home(&[9])), None);
        assert!(!t.game_page_opened(9, &home(&[9])));
        t.l2_started(9, &home(&[]));
        assert!(t.forget_home(&home(&[9])));
        assert!(t.running().is_empty());
    }
}
