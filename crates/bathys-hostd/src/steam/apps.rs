// SPDX-License-Identifier: GPL-2.0-or-later
//! L0 Steam reads (§5.3): `steam.apps.list`, `steam.apps.details`, `steam.user.current`, the app
//! ctx, compatibility tools (`config/config.vdf`), launch options from `localconfig.vdf`, Steam's
//! language (`registry.vdf`) and the CLSTAMP (`steamui/changelist.txt`), plus Home's shortcut.
//!
//! Home is no app (§8.3): its shortcut is identified by the appid recorded in `state.json`, the
//! `homeAppid` a trusted Home reported in `hello`, or a shortcut carrying Bathysphere's owner
//! token (bathys-steam's [`bathys_steam::Shortcut::is_ours`]); it never appears in a list, a
//! detail, a ctx or an event.

use std::collections::BTreeSet;
use std::path::Path;

use bathys_proto::rpc::broker::{AppDetails, AppSummary, CompatTool, ShortcutInfo, SteamUser};
use bathys_steam::vdf::text::Object;
use bathys_steam::{AppListOptions, Steam, SteamRoot};

use crate::types::{rpc_err, AppCtx, AppId, ErrorCode, RpcResult, RpcResultExt};

/// Largest VDF file read here (`config.vdf` and `localconfig.vdf` grow with the library).
pub const MAX_VDF_BYTES: u64 = 32 * 1024 * 1024;

/// Parse a text VDF file, `None` when it is missing, too large or malformed.
pub fn read_vdf(path: &Path, max: u64) -> Option<Object> {
    let bytes = crate::util::fs::read_limited(path, max).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    bathys_steam::vdf::text::parse(&text).ok()
}

/// Strip one pair of surrounding double quotes (Steam stores shortcut paths quoted).
pub fn unquote(s: &str) -> String {
    let t = s.trim();
    t.strip_prefix('"').and_then(|x| x.strip_suffix('"')).unwrap_or(t).to_owned()
}

/// The effective compatibility tool of `appid` (§5.3): Steam's per-app mapping
/// (`CompatToolMapping/<appid>/name`, `perGame: true`), else the default mapping `"0"`
/// (`perGame: false`); `None` when neither names a tool.
pub fn compat_tool(root: &SteamRoot, appid: u32) -> Option<CompatTool> {
    let doc = read_vdf(&root.config_dir().join("config.vdf"), MAX_VDF_BYTES)?;
    let map = doc.path_object(&["InstallConfigStore", "Software", "Valve", "Steam", "CompatToolMapping"])?;
    let name_of =
        |key: &str| map.get_object(key).and_then(|o| o.get_str("name")).map(str::trim).filter(|n| !n.is_empty());
    if let Some(n) = name_of(&appid.to_string()) {
        return Some(CompatTool { name: n.to_owned(), per_game: true });
    }
    name_of("0").map(|n| CompatTool { name: n.to_owned(), per_game: false })
}

/// The launch options of `appid` in the account's `localconfig.vdf` (`""` when the app has
/// none; `None` when the file cannot be read).
pub fn launch_options_from_file(root: &SteamRoot, account: u32, appid: u32) -> Option<String> {
    let doc = read_vdf(&root.localconfig_vdf(account), MAX_VDF_BYTES)?;
    let apps = doc.path_object(&["UserLocalConfigStore", "Software", "Valve", "Steam", "apps"])?;
    Some(apps.get_object(&appid.to_string()).and_then(|a| a.get_str("LaunchOptions")).unwrap_or_default().to_owned())
}

/// Steam's own language name (`english`, `brazilian`, …) from `registry.vdf`.
pub fn steam_language(home: &Path, root: &SteamRoot) -> Option<String> {
    let doc = read_vdf(&root.registry_vdf(home), 4 * 1024 * 1024)?;
    doc.path(&["Registry", "HKCU", "Software", "Valve", "Steam", "language"])
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
}

/// Steam's language names (the client's `Language` setting) mapped to BCP 47.
const STEAM_LANGUAGES: &[(&str, &str)] = &[
    ("arabic", "ar"),
    ("brazilian", "pt-BR"),
    ("bulgarian", "bg"),
    ("czech", "cs"),
    ("danish", "da"),
    ("dutch", "nl"),
    ("english", "en"),
    ("finnish", "fi"),
    ("french", "fr"),
    ("german", "de"),
    ("greek", "el"),
    ("hungarian", "hu"),
    ("indonesian", "id"),
    ("italian", "it"),
    ("japanese", "ja"),
    ("koreana", "ko"),
    ("latam", "es-419"),
    ("norwegian", "nb"),
    ("polish", "pl"),
    ("portuguese", "pt"),
    ("romanian", "ro"),
    ("russian", "ru"),
    ("schinese", "zh-CN"),
    ("spanish", "es"),
    ("swedish", "sv"),
    ("tchinese", "zh-TW"),
    ("thai", "th"),
    ("turkish", "tr"),
    ("ukrainian", "uk"),
    ("vietnamese", "vi"),
];

/// BCP 47 for a Steam language name.
pub fn bcp47_for_steam(lang: &str) -> Option<&'static str> {
    STEAM_LANGUAGES.iter().find(|(s, _)| *s == lang).map(|(_, b)| *b)
}

/// BCP 47 from a POSIX locale (`LANG`): `pt_BR.UTF-8` → `pt-BR`; `C`, `POSIX` or anything
/// unreadable → `None`.
pub fn bcp47_from_posix(lang: &str) -> Option<String> {
    let base = lang.split(['.', '@']).next()?.trim();
    if base.is_empty() || base == "C" || base == "POSIX" {
        return None;
    }
    let mut parts = base.split('_');
    let l = parts.next()?;
    if !(2..=3).contains(&l.len()) || !l.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    match parts.next() {
        Some(r)
            if (r.len() == 2 && r.bytes().all(|b| b.is_ascii_alphabetic()))
                || (r.len() == 3 && r.bytes().all(|b| b.is_ascii_digit())) =>
        {
            Some(format!("{}-{}", l.to_ascii_lowercase(), r.to_ascii_uppercase()))
        }
        Some(_) => None,
        None => Some(l.to_ascii_lowercase()),
    }
}

/// The CLSTAMP of the installed Steam client: the first line of `<root>/steamui/changelist.txt`
/// (the extractor compat-ci uses, §7.1); digits only.
pub fn clstamp(root: &SteamRoot) -> Option<String> {
    let bytes = crate::util::fs::read_limited(&root.path.join("steamui").join("changelist.txt"), 4096).ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let first = text.lines().next()?.trim();
    (!first.is_empty() && first.len() <= 12 && first.bytes().all(|b| b.is_ascii_digit())).then(|| first.to_owned())
}

/// The appids that are Home's shortcut.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HomeIds(pub BTreeSet<u32>);

impl HomeIds {
    /// Is `appid` Home?
    pub fn is_home(&self, appid: u32) -> bool {
        self.0.contains(&appid)
    }
}

/// The appids of Bathysphere's own shortcuts in the current account (Home).
pub async fn own_shortcut_ids(steam: &Steam) -> BTreeSet<u32> {
    match steam.shortcuts().await {
        Ok(list) => list.into_iter().filter(|s| s.is_ours()).map(|s| s.appid).collect(),
        Err(_) => BTreeSet::new(),
    }
}

/// `steam.apps.list` (§5.3): sorted by appid; shortcuts only with `steam.shortcuts.read`;
/// Home never.
pub async fn list(steam: &Steam, installed_only: bool, shortcuts: bool, home: &HomeIds) -> RpcResult<Vec<AppSummary>> {
    let opts = AppListOptions { installed_only, include_shortcuts: shortcuts, include_own_shortcuts: false };
    let apps = steam.apps_list(opts).await.rpc()?;
    let mut seen = BTreeSet::new();
    let mut out: Vec<AppSummary> = apps
        .into_iter()
        .filter(|a| a.appid != 0 && !home.is_home(a.appid))
        .filter(|a| shortcuts || !bathys_steam::shortcuts::is_shortcut_appid(a.appid))
        .filter(|a| seen.insert(a.appid))
        .map(|a| AppSummary {
            appid: AppId(a.appid),
            name: a.name,
            installed: a.installed,
            size_on_disk: a.size_on_disk,
            last_played: a.last_played,
            playtime_minutes: a.playtime_minutes,
        })
        .collect();
    out.sort_by_key(|a| a.appid);
    Ok(out)
}

/// What Steam knows about one app.
#[derive(Debug, Clone)]
pub enum Known {
    /// A Steam app with a manifest.
    App(bathys_steam::InstalledApp),
    /// A non-Steam shortcut.
    Shortcut(bathys_steam::Shortcut),
}

impl Known {
    /// Display name.
    pub fn name(&self) -> &str {
        match self {
            Known::App(a) => &a.name,
            Known::Shortcut(s) => &s.app_name,
        }
    }

    /// Is it a non-Steam shortcut?
    pub fn is_shortcut(&self) -> bool {
        matches!(self, Known::Shortcut(_))
    }

    /// Installed on this device (shortcuts always are).
    pub fn installed(&self) -> bool {
        match self {
            Known::App(a) => a.is_fully_installed(),
            Known::Shortcut(_) => true,
        }
    }
}

/// Look up an app (`ENOENT` when Steam does not know it, or it is Home; `ENOTSUP` without
/// Steam).
pub async fn lookup(steam: &Steam, appid: AppId, home: &HomeIds) -> RpcResult<Known> {
    let not_found = || rpc_err(ErrorCode::Enoent, format!("app {appid} is not known on this device"));
    if home.is_home(appid.0) {
        return Err(not_found());
    }
    if bathys_steam::shortcuts::is_shortcut_appid(appid.0) {
        let list = match steam.shortcuts().await {
            Ok(l) => l,
            Err(bathys_steam::Error::NoUser) => return Err(not_found()),
            Err(e) => return Err(crate::types::IntoRpc::into_rpc(e)),
        };
        return list
            .into_iter()
            .find(|s| s.appid == appid.0 && !s.is_ours())
            .map(Known::Shortcut)
            .ok_or_else(not_found);
    }
    steam.installed_apps().await.rpc()?.into_iter().find(|a| a.appid == appid.0).map(Known::App).ok_or_else(not_found)
}

/// `steam.apps.details` (§5.3).
pub async fn details(steam: &Steam, appid: AppId, with_shortcut_fields: bool, home: &HomeIds) -> RpcResult<AppDetails> {
    let known = lookup(steam, appid, home).await?;
    let root = steam.root().ok();
    let compat = {
        let root = root.clone();
        tokio::task::spawn_blocking(move || root.and_then(|r| compat_tool(&r, appid.0))).await.unwrap_or(None)
    };
    Ok(match known {
        Known::App(a) => AppDetails {
            appid,
            name: a.name.clone(),
            installed: a.is_fully_installed(),
            is_shortcut: false,
            install_dir: a.install_path.as_ref().map(|_| a.install_dir_name.clone()),
            size_on_disk: a.size_on_disk,
            build_id: a.build_id,
            last_updated: a.last_updated,
            compat_tool: compat,
            shortcut: None,
        },
        Known::Shortcut(s) => AppDetails {
            appid,
            name: s.app_name.clone(),
            installed: true,
            is_shortcut: true,
            install_dir: None,
            size_on_disk: None,
            build_id: None,
            last_updated: None,
            compat_tool: compat,
            shortcut: with_shortcut_fields.then(|| ShortcutInfo {
                exe: unquote(&s.exe),
                start_dir: unquote(&s.start_dir),
                launch_options: s.launch_options.clone(),
            }),
        },
    })
}

/// The §5.2 app ctx from Steam's files.
pub async fn app_ctx(steam: &Steam, appid: AppId, home: &HomeIds) -> RpcResult<AppCtx> {
    match lookup(steam, appid, home).await {
        Ok(k) => {
            Ok(AppCtx { appid, name: k.name().to_owned(), is_shortcut: k.is_shortcut(), installed: k.installed() })
        }
        // Steam shows the page and menu of every game in the library; one never installed here has no manifest.
        Err(e) if e.code == ErrorCode::Enoent && !bathys_steam::shortcuts::is_shortcut_appid(appid.0) => {
            Ok(AppCtx { appid, name: String::new(), is_shortcut: false, installed: false })
        }
        Err(e) => Err(e),
    }
}

/// `steam.user.current`: `null` when nobody is logged in (or Steam is absent).
pub async fn current_user(steam: &Steam) -> RpcResult<Option<SteamUser>> {
    match steam.current_user().await {
        Ok(u) => Ok(u.map(|u| SteamUser { steamid: u.steamid, persona: u.persona })),
        Err(bathys_steam::Error::NoUser) => Ok(None),
        Err(e) => Err(crate::types::IntoRpc::into_rpc(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales() {
        assert_eq!(bcp47_for_steam("brazilian"), Some("pt-BR"));
        assert_eq!(bcp47_for_steam("klingon"), None);
        assert_eq!(bcp47_from_posix("pt_BR.UTF-8").as_deref(), Some("pt-BR"));
        assert_eq!(bcp47_from_posix("de_DE@euro").as_deref(), Some("de-DE"));
        assert_eq!(bcp47_from_posix("es_419").as_deref(), Some("es-419"));
        assert_eq!(bcp47_from_posix("fr").as_deref(), Some("fr"));
        assert_eq!(bcp47_from_posix("C.UTF-8"), None);
        assert_eq!(bcp47_from_posix("POSIX"), None);
        assert_eq!(bcp47_from_posix("x\u{1}y"), None);
    }

    #[test]
    fn compat_and_launch_options_from_files() {
        let d = tempfile::tempdir().unwrap();
        let root = SteamRoot::at(d.path(), bathys_steam::InstallKind::Native);
        std::fs::create_dir_all(root.config_dir()).unwrap();
        std::fs::write(
            root.config_dir().join("config.vdf"),
            r#""InstallConfigStore" { "Software" { "Valve" { "Steam" { "CompatToolMapping" {
                "0" { "name" "proton_9" "config" "" "priority" "75" }
                "620" { "name" "GE-Proton10-4" "priority" "250" }
                "70" { "name" "" }
            } } } } }"#,
        )
        .unwrap();
        assert_eq!(compat_tool(&root, 620), Some(CompatTool { name: "GE-Proton10-4".into(), per_game: true }));
        assert_eq!(compat_tool(&root, 70), Some(CompatTool { name: "proton_9".into(), per_game: false }));
        assert_eq!(compat_tool(&root, 1), Some(CompatTool { name: "proton_9".into(), per_game: false }));
        let cfg = root.user_config_dir(7);
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(
            cfg.join("localconfig.vdf"),
            r#""UserLocalConfigStore" { "Software" { "Valve" { "Steam" { "apps" {
                "620" { "LaunchOptions" "XESS=1 %command% -dx12" }
                "70" { "Playtime" "3" }
            } } } } }"#,
        )
        .unwrap();
        assert_eq!(launch_options_from_file(&root, 7, 620).as_deref(), Some("XESS=1 %command% -dx12"));
        assert_eq!(launch_options_from_file(&root, 7, 70).as_deref(), Some(""));
        assert_eq!(launch_options_from_file(&root, 8, 70), None);
    }

    #[test]
    fn clstamp_digits_only() {
        let d = tempfile::tempdir().unwrap();
        let root = SteamRoot::at(d.path(), bathys_steam::InstallKind::Native);
        assert_eq!(clstamp(&root), None);
        std::fs::create_dir_all(d.path().join("steamui")).unwrap();
        std::fs::write(d.path().join("steamui/changelist.txt"), "11272995\nsteamui_websystem\n").unwrap();
        assert_eq!(clstamp(&root).as_deref(), Some("11272995"));
        std::fs::write(d.path().join("steamui/changelist.txt"), "../../x\n").unwrap();
        assert_eq!(clstamp(&root), None);
    }
}
