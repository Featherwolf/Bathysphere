// SPDX-License-Identifier: GPL-2.0-or-later
//! [`Steam`]: one async facade over the L0 modules for hostd.
//!
//! Every method that touches the disk runs on tokio's blocking pool, so it can be awaited from
//! async code directly. Writes (shortcuts, artwork) are serialized by an internal lock that the
//! blocking task itself holds, so a caller that times out and drops the future does not let the
//! next write start while the abandoned one is still running (the work is not interrupted; it
//! finishes in the background). The lock is per [`Steam`] value (clones share it), so create
//! one facade per process and clone it. The Steam root is discovered on each call (Steam may be
//! installed or moved while hostd runs) unless the config pins one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;

use crate::artwork::{ArtworkKind, ArtworkStore, ResetOutcome, SetOutcome};
use crate::cdp::flag::{decky_installed, DebugFlag};
use crate::error::{Error, Result};
use crate::launch::{CommandRunner, LaunchCommand, Launcher, SystemRunner};
use crate::library::{self, AppDetails, AppSummary, InstalledApp, PlayStats};
use crate::paths::{self, InstallKind, SteamRoot};
use crate::running::{ProcScanner, RunningGame};
use crate::shortcuts::{self, Shortcut, ShortcutSpec, ShortcutWrite, ShortcutsFile};
use crate::users::{self, CurrentUser, LoginUser};

/// Configuration of a [`Steam`] facade. Every path is explicit so tests can use temp dirs.
#[derive(Debug, Clone)]
pub struct SteamConfig {
    /// The user's home directory (roots are discovered under it).
    pub home: PathBuf,
    /// Bathysphere's state directory (`$XDG_STATE_HOME/bathysphere`); the artwork ledger and the
    /// debug-flag record live in `<state_dir>/steam/`.
    pub state_dir: PathBuf,
    /// Use this root instead of discovering one.
    pub root: Option<SteamRoot>,
    /// The proc filesystem (default `/proc`).
    pub proc_root: PathBuf,
    /// Only look at processes of this uid (default: the calling user; `None` = all).
    pub proc_uid: Option<u32>,
    /// Filesystem root for system-wide checks such as Decky's unit file (default `/`).
    pub system_root: PathBuf,
    /// Runs `steam` / `xdg-open` (default [`SystemRunner`]).
    pub runner: Arc<dyn CommandRunner>,
}

impl SteamConfig {
    /// Defaults for the real system: `/proc` filtered to the calling user, `/`, [`SystemRunner`].
    pub fn new(home: impl Into<PathBuf>, state_dir: impl Into<PathBuf>) -> Self {
        let sys = ProcScanner::system();
        let uid = {
            use std::os::unix::fs::MetadataExt;
            std::fs::metadata("/proc/self").ok().map(|m| m.uid())
        };
        Self {
            home: home.into(),
            state_dir: state_dir.into(),
            root: None,
            proc_root: sys.root().to_owned(),
            proc_uid: uid,
            system_root: PathBuf::from("/"),
            runner: Arc::new(SystemRunner::new()),
        }
    }
}

/// The `steam.apps.current` result (SPEC §5.3): `{appid, name}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CurrentApp {
    /// App id (shortcut ids have the high bit set).
    pub appid: u32,
    /// Name from the app manifest or the shortcut, empty if unknown.
    pub name: String,
}

/// Options for [`Steam::apps_list`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppListOptions {
    /// Leave out apps that are not fully installed (`steam.apps.list {installedOnly}`).
    pub installed_only: bool,
    /// Include non-Steam shortcuts (default true).
    pub include_shortcuts: bool,
    /// Include Bathysphere's own shortcuts such as the Home app (default false).
    pub include_own_shortcuts: bool,
}

impl Default for AppListOptions {
    fn default() -> Self {
        Self { installed_only: false, include_shortcuts: true, include_own_shortcuts: false }
    }
}

/// Result of [`Steam::set_artwork`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtworkWrite {
    /// What was written and backed up.
    #[serde(flatten)]
    pub outcome: SetOutcome,
    /// Account whose grid folder was used.
    pub account_id: u32,
    /// Steam was running; it may show the new image only after a restart.
    pub steam_running: bool,
}

struct Inner {
    cfg: SteamConfig,
    proc: ProcScanner,
    /// Held by the blocking task for the whole read-modify-write of shortcuts.vdf / the artwork
    /// ledger. A std mutex on purpose: it must stay locked after the awaiting future is dropped.
    write_lock: std::sync::Mutex<()>,
}

/// Async facade over the L0 Steam integration. Cheap to clone.
#[derive(Clone)]
pub struct Steam {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for Steam {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Steam").field("cfg", &self.inner.cfg).finish()
    }
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches('"').to_owned()
}

impl Inner {
    fn root(&self) -> Result<SteamRoot> {
        match &self.cfg.root {
            Some(r) => Ok(r.clone()),
            None => paths::discover(&self.cfg.home).ok_or(Error::SteamNotFound),
        }
    }

    fn current_login_user(&self, root: &SteamRoot) -> Result<Option<LoginUser>> {
        let users = users::login_users(root)?;
        let active = users::active_process(&root.registry_vdf(&self.cfg.home))
            .unwrap_or_else(|e| {
                tracing::debug!(error = %e, "ignoring unreadable registry.vdf");
                None
            })
            // Trust ActiveUser only while the Steam client that wrote it runs. Checking that the
            // pid is a Steam process (not merely alive) guards against pid reuse after a crash;
            // a Flatpak client records its sandbox-namespace pid, which then fails the check
            // and the loginusers.vdf rules decide.
            .filter(|ap| ap.pid.is_none_or(|pid| self.proc.is_steam_client(pid)));
        Ok(users::pick_current_user(&users, active).cloned())
    }

    fn current_account_id(&self, root: &SteamRoot) -> Result<u32> {
        if let Some(u) = self.current_login_user(root)? {
            return Ok(u.account_id);
        }
        match users::userdata_accounts(root).as_slice() {
            [only] => Ok(*only),
            _ => Err(Error::NoUser),
        }
    }

    fn shortcuts(&self, root: &SteamRoot, account: u32) -> Result<Vec<Shortcut>> {
        Ok(ShortcutsFile::load(&root.shortcuts_vdf(account))?.list())
    }

    fn apps_list(&self, opts: AppListOptions) -> Result<Vec<AppSummary>> {
        let root = self.root()?;
        let apps = library::installed_apps(&root)?;
        let account = self.current_account_id(&root).ok();
        let stats: HashMap<u32, PlayStats> = match account {
            Some(a) => library::play_stats(&root, a)?,
            None => HashMap::new(),
        };
        let mut out = library::summaries(&apps, &stats, opts.installed_only);
        if let (true, Some(a)) = (opts.include_shortcuts, account) {
            match self.shortcuts(&root, a) {
                Ok(list) => {
                    for s in list.into_iter().filter(|s| opts.include_own_shortcuts || !s.is_ours()) {
                        let st = stats.get(&s.appid).copied().unwrap_or_default();
                        out.push(AppSummary {
                            appid: s.appid,
                            name: s.app_name,
                            installed: true,
                            size_on_disk: None,
                            last_played: st
                                .last_played
                                .or((s.last_play_time != 0).then_some(u64::from(s.last_play_time))),
                            playtime_minutes: st.playtime_minutes,
                        });
                    }
                }
                Err(e) => tracing::warn!(error = %e, "ignoring unreadable shortcuts.vdf"),
            }
        }
        Ok(out)
    }

    fn app_details(&self, appid: u32) -> Result<Option<AppDetails>> {
        let root = self.root()?;
        if shortcuts::is_shortcut_appid(appid) {
            let Ok(account) = self.current_account_id(&root) else { return Ok(None) };
            return Ok(self.shortcuts(&root, account)?.into_iter().find(|s| s.appid == appid).map(|s| AppDetails {
                appid,
                name: s.app_name,
                installed: true,
                install_dir: Some(unquote(&s.start_dir)).filter(|d| !d.is_empty()),
                size_on_disk: None,
                build_id: None,
                last_updated: None,
            }));
        }
        Ok(library::installed_apps(&root)?.iter().find(|a| a.appid == appid).map(AppDetails::from))
    }

    fn app_name(&self, root: &SteamRoot, appid: u32) -> String {
        if shortcuts::is_shortcut_appid(appid) {
            if let Ok(account) = self.current_account_id(root) {
                if let Ok(list) = self.shortcuts(root, account) {
                    if let Some(s) = list.into_iter().find(|s| s.appid == appid) {
                        return s.app_name;
                    }
                }
            }
            return String::new();
        }
        // Read only the one manifest rather than scanning every library.
        if let Ok(folders) = library::library_folders(root) {
            for f in folders.iter().filter(|f| f.available) {
                let p = f.path.join("steamapps").join(format!("appmanifest_{appid}.acf"));
                if let Ok(Some(doc)) = crate::fsutil::read_text_vdf_opt_max(&p, library::MAX_MANIFEST_BYTES) {
                    if let Some(app) = library::parse_app_manifest(&doc, &f.path, &p) {
                        return app.name;
                    }
                }
            }
        }
        String::new()
    }
}

impl Steam {
    /// A facade with this configuration. Never fails; a missing Steam shows up as
    /// [`Error::SteamNotFound`] from the calls that need it.
    pub fn new(cfg: SteamConfig) -> Self {
        let proc = ProcScanner::new(&cfg.proc_root).with_uid(cfg.proc_uid);
        Self { inner: Arc::new(Inner { cfg, proc, write_lock: std::sync::Mutex::new(()) }) }
    }

    /// The configuration.
    pub fn config(&self) -> &SteamConfig {
        &self.inner.cfg
    }

    async fn blocking<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Inner) -> Result<T> + Send + 'static,
    {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || f(&inner)).await.map_err(|e| Error::Task(e.to_string()))?
    }

    /// Like [`Steam::blocking`], holding the write lock inside the blocking task.
    async fn blocking_write<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Inner) -> Result<T> + Send + 'static,
    {
        self.blocking(move |i| {
            // A panic while holding the lock cannot leave our files half-written (writes are
            // atomic), so a poisoned lock is still usable.
            let _guard = i.write_lock.lock().unwrap_or_else(|p| p.into_inner());
            f(i)
        })
        .await
    }

    /// The Steam root in use (pinned or discovered).
    pub fn root(&self) -> Result<SteamRoot> {
        self.inner.root()
    }

    /// Every Steam installation under the home directory.
    pub fn roots(&self) -> Vec<SteamRoot> {
        paths::discover_roots(&self.inner.cfg.home)
    }

    /// The proc scanner used for running-app detection.
    pub fn proc(&self) -> &ProcScanner {
        &self.inner.proc
    }

    /// True if the Steam client process is running.
    pub async fn steam_running(&self) -> bool {
        self.blocking(|i| Ok(i.proc.steam_running())).await.unwrap_or(false)
    }

    /// All users in `loginusers.vdf`.
    pub async fn users(&self) -> Result<Vec<LoginUser>> {
        self.blocking(|i| users::login_users(&i.root()?)).await
    }

    /// The current user (full record), see [`crate::users`] for the rule.
    pub async fn current_login_user(&self) -> Result<Option<LoginUser>> {
        self.blocking(|i| i.current_login_user(&i.root()?)).await
    }

    /// `steam.user.current`: `{steamid, persona}` or `None`.
    pub async fn current_user(&self) -> Result<Option<CurrentUser>> {
        Ok(self.current_login_user().await?.as_ref().map(CurrentUser::from))
    }

    /// Account id whose `userdata` folder to use: the current user, else the only
    /// `userdata/<id>` folder. [`Error::NoUser`] otherwise.
    pub async fn current_account_id(&self) -> Result<u32> {
        self.blocking(|i| i.current_account_id(&i.root()?)).await
    }

    /// Every app with a manifest, in every library.
    pub async fn installed_apps(&self) -> Result<Vec<InstalledApp>> {
        self.blocking(|i| library::installed_apps(&i.root()?)).await
    }

    /// `steam.apps.list`: installed Steam apps with play stats, then non-Steam shortcuts.
    /// Owned-but-not-installed Steam apps are not listed: their names are only in Steam's binary
    /// app cache (L2 provides them).
    pub async fn apps_list(&self, opts: AppListOptions) -> Result<Vec<AppSummary>> {
        self.blocking(move |i| i.apps_list(opts)).await
    }

    /// `steam.apps.details`: `None` if the app is neither installed nor a shortcut.
    pub async fn app_details(&self, appid: u32) -> Result<Option<AppDetails>> {
        self.blocking(move |i| i.app_details(appid)).await
    }

    /// Every running game found in `/proc` (see [`crate::running`]).
    pub async fn running_games(&self) -> Result<Vec<RunningGame>> {
        self.blocking(|i| Ok(i.proc.running_games())).await
    }

    /// `steam.apps.current`: the foreground game with its name, or `None`. Bathysphere's own
    /// shortcuts (the Home app) are not games and are skipped: while Home is open and nothing
    /// else runs this is `None`. [`Steam::running_games`] still lists them.
    pub async fn current_app(&self) -> Result<Option<CurrentApp>> {
        self.blocking(|i| {
            let games = i.proc.running_games();
            if games.is_empty() {
                return Ok(None);
            }
            let root = i.root().ok();
            let own: Vec<u32> = if games.iter().any(|g| shortcuts::is_shortcut_appid(g.appid)) {
                root.as_ref()
                    .and_then(|r| Some((r, i.current_account_id(r).ok()?)))
                    .and_then(|(r, a)| i.shortcuts(r, a).ok())
                    .map(|l| l.into_iter().filter(Shortcut::is_ours).map(|s| s.appid).collect())
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            let Some(g) = games.into_iter().find(|g| !own.contains(&g.appid)) else { return Ok(None) };
            let name = root.map(|r| i.app_name(&r, g.appid)).unwrap_or_default();
            Ok(Some(CurrentApp { appid: g.appid, name }))
        })
        .await
    }

    /// `steam.apps.launch`: start a game through `steam://rungameid/`.
    pub async fn launch(&self, appid: u32) -> Result<LaunchCommand> {
        self.blocking(move |i| {
            let flatpak = i.root().map(|r| r.kind == InstallKind::Flatpak).unwrap_or(false);
            Launcher::new(i.cfg.runner.clone(), flatpak).run_game(appid)
        })
        .await
    }

    /// Open any `steam://` URL with the same launcher rules.
    pub async fn open_steam_url(&self, url: String) -> Result<LaunchCommand> {
        self.blocking(move |i| {
            let flatpak = i.root().map(|r| r.kind == InstallKind::Flatpak).unwrap_or(false);
            Launcher::new(i.cfg.runner.clone(), flatpak).open_url(&url)
        })
        .await
    }

    /// Non-Steam shortcuts of the current account.
    pub async fn shortcuts(&self) -> Result<Vec<Shortcut>> {
        self.blocking(|i| {
            let root = i.root()?;
            let a = i.current_account_id(&root)?;
            i.shortcuts(&root, a)
        })
        .await
    }

    /// Create or update one of Bathysphere's shortcuts (e.g. [`ShortcutSpec::home`]) for the
    /// current account. See [`crate::shortcuts`] for the ownership and write rules.
    pub async fn upsert_shortcut(&self, spec: ShortcutSpec) -> Result<ShortcutWrite> {
        self.blocking_write(move |i| {
            let root = i.root()?;
            let a = i.current_account_id(&root)?;
            shortcuts::upsert_owned_shortcut(&root.shortcuts_vdf(a), &spec, i.proc.steam_running())
        })
        .await
    }

    /// Remove Bathysphere's shortcut `key` from the current account (`None` if absent).
    pub async fn remove_shortcut(&self, key: String) -> Result<Option<ShortcutWrite>> {
        self.blocking_write(move |i| {
            let root = i.root()?;
            let a = i.current_account_id(&root)?;
            shortcuts::remove_owned_shortcut(&root.shortcuts_vdf(a), &key, i.proc.steam_running())
        })
        .await
    }

    /// The artwork store (ledger in the state directory).
    pub fn artwork_store(&self) -> ArtworkStore {
        ArtworkStore::new(&self.inner.cfg.state_dir)
    }

    /// `steam.artwork.set` for the current account. `data` must be PNG or JPEG, ≤ 10 MB.
    pub async fn set_artwork(&self, appid: u32, kind: ArtworkKind, data: Vec<u8>) -> Result<ArtworkWrite> {
        if appid == 0 {
            return Err(Error::InvalidArgument("appid 0 is not an app".into()));
        }
        crate::artwork::validate_image(&data)?;
        self.blocking_write(move |i| {
            let root = i.root()?;
            let a = i.current_account_id(&root)?;
            let outcome = ArtworkStore::new(&i.cfg.state_dir).set(&root.grid_dir(a), appid, kind, &data)?;
            Ok(ArtworkWrite { outcome, account_id: a, steam_running: i.proc.steam_running() })
        })
        .await
    }

    /// `steam.artwork.reset` for the current account: undo only what Bathysphere wrote.
    pub async fn reset_artwork(&self, appid: u32, kind: ArtworkKind) -> Result<ResetOutcome> {
        if appid == 0 {
            return Err(Error::InvalidArgument("appid 0 is not an app".into()));
        }
        self.blocking_write(move |i| {
            let root = i.root()?;
            let a = i.current_account_id(&root)?;
            ArtworkStore::new(&i.cfg.state_dir).reset(&root.grid_dir(a), appid, kind)
        })
        .await
    }

    /// The debug-port flag manager for this home and state directory.
    pub fn debug_flag(&self) -> DebugFlag {
        DebugFlag::new(&self.inner.cfg.home, &self.inner.cfg.state_dir)
    }

    /// True if Decky Loader is installed (see [`decky_installed`]).
    pub fn decky_installed(&self) -> bool {
        decky_installed(&self.inner.cfg.home, &self.inner.cfg.system_root)
    }

    /// Home directory in use.
    pub fn home(&self) -> &Path {
        &self.inner.cfg.home
    }
}
