// SPDX-License-Identifier: MIT
//! `ui.navigate` (§5.6, Phase D): the path a plugin passes opens one of its declared routes, a Steam page on the
//! reviewed list, or nothing.

use std::collections::BTreeMap;

use crate::manifest::{Manifest, RouteDef};

/// The reviewed Steam pages (§5.6): a path pattern and the `steam://` URL hostd hands to Steam for it, `{appid}`
/// standing for the value of the pattern's `:appid` segment (a Steam app id) and `{page}` for that of `:page` (a
/// settings page of [`SETTINGS_PAGES`], by its URL name).
pub const STEAM_PAGES: &[(&str, &str)] = &[
    ("/library/app/:appid", "steam://nav/games/details/{appid}"),
    ("steam://nav/games/details/:appid", "steam://nav/games/details/{appid}"),
    ("/library", "steam://open/library"),
    ("/library/home", "steam://open/library"),
    ("steam://store/:appid", "steam://store/{appid}"),
    ("/store", "steam://store"),
    ("/settings/:page", "steam://open/settings/{page}"),
];

/// The settings pages a `/settings/:page` path may open: Steam's route segment and the name its `steam://` URL uses.
pub const SETTINGS_PAGES: &[(&str, &str)] = &[
    ("system", "system"),
    ("internet", "network"),
    ("storage", "storage"),
    ("bluetooth", "bluetooth"),
    ("display", "display"),
    ("power", "power"),
    ("audio", "audio"),
    ("controller", "controller"),
    ("keyboard", "keyboard"),
    ("customization", "customization"),
    ("accessibility", "accessibility"),
    ("notifications", "notifications"),
    ("friends", "friends"),
    ("downloads", "downloads"),
    ("cloud", "cloud"),
    ("ingame", "ingame"),
    ("compatibility", "compatibility"),
    ("gamerecording", "gamerecording"),
    ("home", "home"),
    ("library", "library"),
    ("store", "store"),
    ("developer", "developer"),
];

/// What a `ui.navigate` path opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Navigation<'a> {
    /// A declared route, with the values the path gives its `:name` segments.
    Route(&'a RouteDef, BTreeMap<String, String>),
    /// A reviewed Steam page: the `steam://` URL to hand to Steam.
    SteamPage(String),
}

/// What `path` opens for the plugin of `m` (§5.6): its declared route, even where a Steam page has the same path,
/// else a reviewed Steam page, else nothing.
pub fn navigate<'a>(m: &'a Manifest, path: &str) -> Option<Navigation<'a>> {
    if let Some((r, p)) = m.contributes.routes.iter().find_map(|r| Some((r, params(&r.path, path)?))) {
        return Some(Navigation::Route(r, p));
    }
    STEAM_PAGES.iter().find_map(|(pattern, url)| {
        let p = params(pattern, path)?;
        let appid = match p.get("appid") {
            Some(a) => Some(a.parse::<u32>().ok().filter(|n| *n > 0 && a.bytes().all(|b| b.is_ascii_digit()))?),
            None => None,
        };
        let page = match p.get("page") {
            Some(s) => Some(SETTINGS_PAGES.iter().find(|(seg, _)| seg == s)?.1),
            None => None,
        };
        let url = url.replace("{appid}", &appid.map(|a| a.to_string()).unwrap_or_default());
        Some(Navigation::SteamPage(url.replace("{page}", page.unwrap_or_default())))
    })
}

/// The values `path` gives the `:name` segments of `pattern` when it matches: as many `/`-separated segments, each
/// equal to the pattern's, or a non-empty value for a `:name` one.
pub fn params(pattern: &str, path: &str) -> Option<BTreeMap<String, String>> {
    let (want, got): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), path.split('/').collect());
    if want.len() != got.len() {
        return None;
    }
    let mut out = BTreeMap::new();
    for (w, g) in want.into_iter().zip(got) {
        match w.strip_prefix(':') {
            Some(name) if !g.is_empty() => {
                out.insert(name.to_owned(), g.to_owned());
            }
            None if w == g => {}
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(routes: &str) -> Manifest {
        Manifest::parse(&format!(
            r#"{{"manifestVersion":1,"id":"io.example.nav.test","name":"Nav","version":"1.0.0","description":"d",
            "api":"^1.2","contributes":{{"routes":{routes}}}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn routes_first_then_steam_pages_then_nothing() {
        let m = manifest(
            r#"[{"id":"big","title":"Big","path":"/notes"},{"id":"game","title":"Game","path":"/notes/:appid/:tab"},
            {"id":"lib","title":"Mine","path":"/library/home"}]"#,
        );
        let route = |path: &str| match navigate(&m, path) {
            Some(Navigation::Route(r, p)) => Some((r.id.as_str(), p)),
            _ => None,
        };
        assert_eq!(route("/notes"), Some(("big", BTreeMap::new())));
        let p = BTreeMap::from([("appid".to_owned(), "570".to_owned()), ("tab".to_owned(), "a b".to_owned())]);
        assert_eq!(route("/notes/570/a b"), Some(("game", p)));
        // A declared route wins over the Steam page of the same path.
        assert_eq!(route("/library/home").map(|r| r.0), Some("lib"));
        for no in ["/notes/", "/notes/570", "/notes//x", "/notes/570/x/y", "notes", "/Notes", ""] {
            assert_eq!(route(no), None, "{no}");
        }
        let page = |path: &str| match navigate(&m, path) {
            Some(Navigation::SteamPage(url)) => Some(url),
            _ => None,
        };
        assert_eq!(page("/library/app/570").as_deref(), Some("steam://nav/games/details/570"));
        assert_eq!(page("steam://nav/games/details/4294967295").as_deref(), Some("steam://nav/games/details/4294967295"));
        assert_eq!(page("/library").as_deref(), Some("steam://open/library"));
        assert_eq!(page("steam://store/440").as_deref(), Some("steam://store/440"));
        assert_eq!(page("/store").as_deref(), Some("steam://store"));
        assert_eq!(page("/settings/developer").as_deref(), Some("steam://open/settings/developer"));
        assert_eq!(page("/settings/internet").as_deref(), Some("steam://open/settings/network"));
        // Only app ids and the listed settings pages reach a URL: nothing a plugin writes is passed on as it is.
        for no in [
            "/library/app/0",
            "/library/app/4294967296",
            "/library/app/+570",
            "/library/app/570/achievements",
            "/library/app/x",
            "steam://store/570/../../openurl",
            "steam://openurl/https://example.com",
            "/settings/security",
            "/settings/../internal",
            "/settings",
            "/zoo",
            "/",
        ] {
            assert_eq!(navigate(&m, no), None, "{no}");
        }
    }

    /// §5.6's table of reviewed Steam pages is this list.
    #[test]
    fn the_spec_lists_the_reviewed_pages() {
        let spec = include_str!("../../../docs/spec/SPEC.md");
        let s56 = &spec[spec.find("### 5.6 Decky frontends").unwrap()..spec.find("## 6. UI trees").unwrap()];
        let rows: Vec<(&str, &str)> = s56
            .lines()
            .filter_map(|l| l.trim_start().strip_prefix("| `"))
            .filter_map(|l| {
                let cells: Vec<&str> = l.split(" | ").collect();
                Some((cells[0].strip_suffix('`')?, cells.get(2)?.trim_end_matches(" |").trim_matches('`')))
            })
            .collect();
        assert_eq!(rows, STEAM_PAGES);
        let pages: Vec<String> =
            SETTINGS_PAGES.iter().map(|(seg, name)| if seg == name { format!("`{seg}`") } else { format!("`{seg}` (`{name}`)") }).collect();
        let text = s56.split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(text.contains(&pages.join(", ")), "§5.6 lists the settings pages: {}", pages.join(", "));
    }
}
