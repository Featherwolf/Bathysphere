// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys home add|remove` (SPEC §8.3, §9.4): write or remove the Bathysphere Home non-Steam
//! shortcut through bathys-steam. Refused while Steam runs (Steam keeps its own copy of the
//! shortcuts and would overwrite the change); Bathysphere never restarts Steam.
//!
//! Everything the write creates in the Steam folder is recorded in the install manifest first,
//! with a rule that lets uninstall remove only what Bathysphere made, so uninstall leaves the
//! Steam folder as it was: a missing `userdata/`, `userdata/<account>/` or `config/` folder as
//! `{"dir"}` (removed with rmdir, so only while empty); a missing `shortcuts.vdf` as `{"file",
//! "removeIf": "empty-steam-shortcuts"}` (removed only while it holds no shortcuts); and the
//! backup bathys-steam makes of an existing `shortcuts.vdf` as `{"file", "removeIf":
//! "unchanged", "sha256"}` (the SHA-256 of the file it copies; removed only while unchanged).
//! A path some entry already records (install.sh records the folders and `shortcuts.vdf` in
//! advance) is not recorded again. Paths are written the way install.sh writes them (the Steam
//! root resolved, with `HOME` as given; a root outside the home folder through the path in the
//! home folder that leads there). A backup entry whose write made no backup is dropped again
//! (bathys-steam never replaces a file at the backup path). Only the temporary files bathys-steam
//! writes (`.shortcuts.vdf.bathys-tmp-*`) cannot be named in advance; uninstall removes them.
//!
//! The appid is recorded in the install manifest (`{shortcut: <appid>}`) and, while hostd is not
//! running, in `state.json` (`homeAppid`; a running hostd learns it from Home's `hello` and from
//! the shortcut's exe).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use bathys_doctor::install_manifest as im;
use bathys_proto::Paths;
use bathys_steam::paths::SteamRoot;
use bathys_steam::shortcuts::{self, ShortcutSpec, ShortcutsFile, HOME_KEY};
use serde_json::{json, Value};

use crate::{Done, Fail, EXIT_FAILED, EXIT_REFUSED, EXIT_USAGE};

/// What `home` needs from the caller.
pub struct HomeCtx<'a> {
    /// Resolved paths.
    pub paths: &'a Paths,
    /// The user's home.
    pub home: PathBuf,
    /// Is Steam running?
    pub steam_running: bool,
    /// Did hostd answer on its socket?
    pub hostd_running: bool,
    /// `--account`.
    pub account: Option<u32>,
}

/// The notice printed after a change.
pub const STEAM_NOTICE: &str =
    "Steam reads its shortcuts when it starts, so the change shows the next time Steam starts. \
Bathysphere never restarts Steam for you.";

const RUNNING_REFUSAL: &str = "Steam is running. It keeps its own copy of your shortcuts and would overwrite the change. \
Quit Steam (in Game Mode: switch to Desktop Mode and quit Steam there), then run this again. Bathysphere never restarts Steam.";

fn root_and_accounts(cx: &HomeCtx) -> Result<(SteamRoot, Vec<u32>), Fail> {
    let root = bathys_steam::paths::discover(&cx.home).ok_or_else(|| {
        Fail::new(
            EXIT_FAILED,
            "no Steam installation found in your home folder; start Steam once, quit it, and try again",
        )
    })?;
    let accounts = bathys_steam::users::userdata_accounts(&root);
    Ok((root, accounts))
}

fn pick_account(cx: &HomeCtx, root: &SteamRoot, accounts: &[u32]) -> Result<u32, Fail> {
    if let Some(a) = cx.account {
        if accounts.contains(&a) {
            return Ok(a);
        }
        return Err(Fail::new(EXIT_USAGE, "--account names no Steam account on this device"));
    }
    let users = bathys_steam::users::login_users(root).unwrap_or_default();
    if let Some(u) = bathys_steam::users::pick_current_user(&users, None) {
        if accounts.contains(&u.account_id) || accounts.is_empty() {
            return Ok(u.account_id);
        }
    }
    match accounts {
        [one] => Ok(*one),
        [] => Err(Fail::new(EXIT_FAILED, "Steam has no user data yet; log in to Steam once, quit it, and try again")),
        _ => Err(Fail::new(EXIT_USAGE, "several Steam accounts use this device; choose one with --account <id> (the number of its userdata folder)")),
    }
}

/// Write `state.json`'s `homeAppid` (only while hostd is not running; other fields are kept).
fn record_state(state_file: &Path, appid: Option<u32>) -> std::io::Result<()> {
    let mut v: Value = match std::fs::read(state_file) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if appid.is_none() {
                return Ok(());
            }
            json!({})
        }
        Err(e) => return Err(e),
    };
    let Some(m) = v.as_object_mut() else {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "state.json is not an object"));
    };
    match appid {
        Some(a) => {
            m.insert("homeAppid".into(), a.into());
        }
        None => {
            if m.remove("homeAppid").is_none() {
                return Ok(());
            }
        }
    }
    let dir = state_file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".state.json.{}.tmp", std::process::id()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&tmp)?;
    f.write_all(serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, state_file)
}

/// Something the next write creates in the Steam folder.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Planned {
    /// A folder (`userdata/`, `userdata/<account>/`, `config/`).
    Dir(PathBuf),
    /// `shortcuts.vdf` itself.
    Vdf(PathBuf),
    /// The backup of the existing `shortcuts.vdf`, with that file's SHA-256.
    Backup(PathBuf, String),
}

fn absent(p: &Path) -> bool {
    p.symlink_metadata().is_err()
}

/// What writing `vdf` (of `account` in `root`) creates: the missing folders on the way, the file
/// when it is missing, else the backup when nothing is at its path yet.
fn plan(root: &SteamRoot, account: u32, vdf: &Path) -> Result<Vec<Planned>, Fail> {
    let mut out = Vec::new();
    let ud = root.userdata_dir();
    for d in [ud.clone(), ud.join(account.to_string()), root.user_config_dir(account)] {
        if absent(&d) {
            out.push(Planned::Dir(d));
        }
    }
    if absent(vdf) {
        out.push(Planned::Vdf(vdf.to_owned()));
    } else {
        let b = shortcuts::backup_path(vdf);
        if absent(&b) {
            let bytes = std::fs::read(vdf)
                .map_err(|e| Fail::new(EXIT_FAILED, format!("cannot read {}: {e}", vdf.display())))?;
            out.push(Planned::Backup(b, bathys_doctor::archive::sha256_hex(&bytes)));
        }
    }
    Ok(out)
}

/// Records what a write creates in one Steam root, in install.sh's forms.
struct Recorder {
    manifest: PathBuf,
    home: PathBuf,
    home_real: Option<PathBuf>,
    root_real: PathBuf,
    /// The root as install.sh writes it (lib/common.sh `bs_each_steam_root`, `BS_SR_BASE`).
    base: PathBuf,
    aliases: Vec<PathBuf>,
}

fn join_rel(base: &Path, rel: &Path) -> PathBuf {
    if rel.as_os_str().is_empty() {
        base.to_owned()
    } else {
        base.join(rel)
    }
}

impl Recorder {
    fn new(cx: &HomeCtx, root: &SteamRoot) -> Recorder {
        let home_real = std::fs::canonicalize(&cx.home).ok();
        let root_real = root.path.clone();
        let base = match home_real.as_deref().and_then(|h| root_real.strip_prefix(h).ok()) {
            Some(rest) => join_rel(&cx.home, rest),
            None => root.aliases.first().cloned().unwrap_or_else(|| root_real.clone()),
        };
        Recorder {
            manifest: cx.paths.install_manifest_file(),
            home: cx.home.clone(),
            home_real,
            root_real,
            base,
            aliases: root.aliases.clone(),
        }
    }

    /// The form a path under the root is recorded in; refused when it is not plain text (the
    /// installer's reader takes only UTF-8 without control characters).
    fn form(&self, p: &Path) -> Result<String, Fail> {
        let rel = p.strip_prefix(&self.root_real).unwrap_or(Path::new(""));
        let f = join_rel(&self.base, rel);
        match f.to_str() {
            Some(s) if !s.chars().any(char::is_control) => Ok(s.to_owned()),
            _ => Err(Fail::new(
                EXIT_FAILED,
                format!(
                    "cannot record {} in the install manifest: its name is not plain text, so nothing was written",
                    f.display()
                ),
            )),
        }
    }

    /// Every way the path may already be recorded: install.sh's form, resolved, through each
    /// candidate root path, and with the resolved home written as `HOME`.
    fn variants(&self, p: &Path) -> Vec<String> {
        let rel = p.strip_prefix(&self.root_real).unwrap_or(Path::new(""));
        let mut v = vec![join_rel(&self.base, rel), join_rel(&self.root_real, rel)];
        v.extend(self.aliases.iter().map(|a| join_rel(a, rel)));
        if let Some(h) = &self.home_real {
            if let Ok(rest) = join_rel(&self.root_real, rel).strip_prefix(h) {
                v.push(join_rel(&self.home, rest));
            }
        }
        let mut out: Vec<String> = v.iter().filter_map(|p| p.to_str().map(str::to_owned)).collect();
        out.dedup();
        out
    }

    fn io_fail(&self, what: &str, e: std::io::Error) -> Fail {
        Fail::new(EXIT_FAILED, format!("{what} {}: {e}", self.manifest.display()))
    }

    /// Record `plan` (and the shortcut entry) in one manifest change, before the write. Returns
    /// the entries added.
    fn record(&self, plan: &[Planned], shortcut: Option<u32>) -> Result<Vec<Value>, Fail> {
        let mut want: Vec<(Value, Vec<String>, bool)> = Vec::new();
        for p in plan {
            match p {
                Planned::Dir(d) => want.push((im::dir_entry(&self.form(d)?), self.variants(d), false)),
                Planned::Vdf(f) => want.push((im::empty_shortcuts_entry(&self.form(f)?), self.variants(f), false)),
                Planned::Backup(b, sha) => {
                    want.push((im::unchanged_entry(&self.form(b)?, sha), self.variants(b), true))
                }
            }
        }
        let shortcut = shortcut.map(im::shortcut_entry);
        im::edit(&self.manifest, |entries| {
            let mut added = Vec::new();
            for (entry, variants, replace) in &want {
                if *replace {
                    // Nothing is at the backup path, so an older entry for it (install.sh's
                    // advance record of an earlier version, or one whose write made no backup)
                    // protects nothing: the exact rule replaces it.
                    entries.retain(|e| {
                        let file_like = e.get("file").is_some() || e.get("path").is_some();
                        !(file_like && im::entry_path(e).is_some_and(|p| variants.iter().any(|v| v == p)))
                    });
                } else if variants.iter().any(|v| im::records(entries, v)) {
                    continue;
                }
                entries.push(entry.clone());
                added.push(entry.clone());
            }
            if let Some(s) = &shortcut {
                if !entries.contains(s) {
                    entries.push(s.clone());
                    added.push(s.clone());
                }
            }
            added
        })
        .map_err(|e| self.io_fail("nothing was written: cannot record the change in", e))
    }

    /// Remove `entries` from the manifest.
    fn forget(&self, entries: &[Value]) -> std::io::Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        im::edit(&self.manifest, |e| e.retain(|x| !entries.contains(x)))
    }

    /// After the write: a backup entry for a backup the write did not make leaves again.
    fn settle(&self, added: &[Value], made_backup: bool) -> Result<(), Fail> {
        if made_backup {
            return Ok(());
        }
        let stale: Vec<Value> = added
            .iter()
            .filter(|e| e.get("removeIf").and_then(Value::as_str) == Some(im::REMOVE_IF_UNCHANGED))
            .cloned()
            .collect();
        self.forget(&stale).map_err(|e| self.io_fail("the shortcuts file was written, but updating", e))
    }

    /// After a failed write: the entries added for paths that do not exist (and the shortcut
    /// entry) leave again. Best effort: the write's error is what the user sees.
    fn undo(&self, added: &[Value]) {
        let gone: Vec<Value> =
            added.iter().filter(|e| im::entry_path(e).is_none_or(|p| absent(Path::new(p)))).cloned().collect();
        let _ = self.forget(&gone);
    }
}

/// `bathys home add`.
pub fn add(cx: &HomeCtx) -> Result<Done, Fail> {
    if cx.steam_running {
        return Err(Fail::new(EXIT_REFUSED, RUNNING_REFUSAL));
    }
    let exe = cx.paths.bin("bathys-overlay");
    if !exe.is_file() {
        return Err(Fail::new(EXIT_FAILED, format!("{} is not installed; install Bathysphere first", exe.display())));
    }
    let (root, accounts) = root_and_accounts(cx)?;
    let account = pick_account(cx, &root, &accounts)?;
    let vdf = root.shortcuts_vdf(account);
    let spec = ShortcutSpec::home(&exe);
    let cannot = |e: bathys_steam::Error| Fail::new(EXIT_FAILED, format!("cannot write {}: {e}", vdf.display()));
    // The same change in memory first: it says whether the file will be written, and the appid.
    let mut file = ShortcutsFile::load(&vdf).map_err(cannot)?;
    let up = file.upsert_owned(&spec).map_err(cannot)?;
    let planned = if up.changed || absent(&vdf) { plan(&root, account, &vdf)? } else { Vec::new() };
    let rec = Recorder::new(cx, &root);
    let added = rec.record(&planned, Some(up.appid))?;
    let w = match shortcuts::upsert_owned_shortcut(&vdf, &spec, false) {
        Ok(w) => w,
        Err(e) => {
            rec.undo(&added);
            return Err(cannot(e));
        }
    };
    rec.settle(&added, w.backup.is_some())?;
    let manifest = cx.paths.install_manifest_file();
    if w.appid != up.appid {
        // Not expected (the same spec gives the same appid); keep the record right anyway.
        im::append(&manifest, im::shortcut_entry(w.appid)).map_err(|e| {
            Fail::new(
                EXIT_FAILED,
                format!("the shortcut was written, but recording it in {} failed: {e}", manifest.display()),
            )
        })?;
    }
    let state_note = if cx.hostd_running {
        "hostd is running; it recognises Home by its program and when Home connects.".to_owned()
    } else {
        record_state(&cx.paths.state_file(), Some(w.appid)).map_err(|e| {
            Fail::new(
                EXIT_FAILED,
                format!("the shortcut was written, but updating {} failed: {e}", cx.paths.state_file().display()),
            )
        })?;
        "Recorded in Bathysphere's state.".to_owned()
    };
    let what = if w.created {
        "Added \"Bathysphere\" to your Steam library"
    } else if w.changed {
        "Updated the \"Bathysphere\" shortcut in your Steam library"
    } else {
        "The \"Bathysphere\" shortcut is already in your Steam library"
    };
    let text = format!(
        "{what} (non-Steam shortcut, appid {}).\n{}\n{state_note}\n{STEAM_NOTICE}\n",
        w.appid,
        w.backup
            .as_ref()
            .map(|b| format!("The previous shortcuts file is kept as {}.", b.display()))
            .unwrap_or_default()
    )
    .replace("\n\n", "\n");
    let recorded: Vec<&Value> =
        added.iter().filter(|e| im::entry_path(e).is_some_and(|p| !absent(Path::new(p)))).collect();
    Ok(Done {
        text,
        json: json!({"appid": w.appid, "gameId": w.game_id, "created": w.created, "changed": w.changed,
                     "path": w.path, "backup": w.backup, "recorded": recorded, "notice": STEAM_NOTICE}),
    })
}

/// `bathys home remove`: the shortcut goes from every account (or the `--account` one) of every
/// Steam installation in the home folder, so a shortcut `home add` made in Flatpak Steam before a
/// native Steam appeared (which `home add` then prefers) is still removed.
pub fn remove(cx: &HomeCtx) -> Result<Done, Fail> {
    if cx.steam_running {
        return Err(Fail::new(EXIT_REFUSED, RUNNING_REFUSAL));
    }
    let roots = bathys_steam::paths::discover_roots(&cx.home);
    if roots.is_empty() {
        root_and_accounts(cx)?;
    }
    let mut work: Vec<(SteamRoot, Vec<u32>)> = Vec::new();
    for root in roots {
        let accounts = bathys_steam::users::userdata_accounts(&root);
        let targets = match cx.account {
            Some(a) => accounts.into_iter().filter(|x| *x == a).collect(),
            None => accounts,
        };
        work.push((root, targets));
    }
    if cx.account.is_some() && work.iter().all(|(_, t)| t.is_empty()) {
        return Err(Fail::new(EXIT_USAGE, "--account names no Steam account on this device"));
    }
    let mut removed = Vec::new();
    let mut recorded = Vec::new();
    for (root, targets) in &work {
        let rec = Recorder::new(cx, root);
        for &a in targets {
            let vdf = root.shortcuts_vdf(a);
            if !vdf.exists() {
                continue;
            }
            let cannot =
                |e: bathys_steam::Error| Fail::new(EXIT_FAILED, format!("cannot update {}: {e}", vdf.display()));
            // Only a file that holds our shortcut is written (and backed up first).
            if ShortcutsFile::load(&vdf).map_err(cannot)?.find_owned(HOME_KEY).is_none() {
                continue;
            }
            let added = rec.record(&plan(root, a, &vdf)?, None)?;
            match shortcuts::remove_owned_shortcut(&vdf, HOME_KEY, false) {
                Ok(w) => {
                    rec.settle(&added, w.as_ref().is_some_and(|w| w.backup.is_some()))?;
                    if let Some(w) = w {
                        removed.push(w);
                        recorded.extend(
                            added.into_iter().filter(|e| im::entry_path(e).is_some_and(|p| !absent(Path::new(p)))),
                        );
                    }
                }
                Err(e) => {
                    rec.undo(&added);
                    return Err(cannot(e));
                }
            }
        }
    }
    let manifest = cx.paths.install_manifest_file();
    for w in &removed {
        im::remove(&manifest, &im::shortcut_entry(w.appid)).map_err(|e| {
            Fail::new(EXIT_FAILED, format!("the shortcut was removed, but updating {} failed: {e}", manifest.display()))
        })?;
    }
    if !cx.hostd_running && !removed.is_empty() {
        record_state(&cx.paths.state_file(), None).map_err(|e| {
            Fail::new(
                EXIT_FAILED,
                format!("the shortcut was removed, but updating {} failed: {e}", cx.paths.state_file().display()),
            )
        })?;
    }
    let text = if removed.is_empty() {
        "There is no Bathysphere Home shortcut in your Steam library.\n".to_owned()
    } else {
        format!(
            "Removed the \"Bathysphere\" shortcut (appid {}).\n{STEAM_NOTICE}\n",
            removed.iter().map(|w| w.appid.to_string()).collect::<Vec<_>>().join(", ")
        )
    };
    Ok(Done {
        text,
        json: json!({"removed": removed.iter().map(|w| json!({"appid": w.appid, "path": w.path, "backup": w.backup})).collect::<Vec<_>>(),
                     "recorded": recorded, "notice": STEAM_NOTICE}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_paths(home: &Path) -> Paths {
        Paths::from_vars(|k| match k {
            "HOME" => Some(home.as_os_str().to_owned()),
            "BATHYS_HOME" => Some(home.join("bh").into_os_string()),
            _ => None,
        })
        .unwrap()
    }

    /// Paths are recorded as install.sh writes them: through `HOME` as given when the root is
    /// in the home folder, else through the link in the home folder; any of the forms counts as
    /// recorded already.
    #[test]
    fn recorded_forms_follow_the_installer() {
        let t = tempfile::tempdir().unwrap();
        let real_home = t.path().join("real home");
        std::fs::create_dir_all(real_home.join(".local/share/Steam/userdata/7/config")).unwrap();
        // HOME is a link to the real folder (as /home -> /var/home on some systems).
        let home = t.path().join("home");
        std::os::unix::fs::symlink(&real_home, &home).unwrap();
        std::fs::create_dir_all(real_home.join(".steam")).unwrap();
        std::os::unix::fs::symlink(real_home.join(".local/share/Steam"), real_home.join(".steam/steam")).unwrap();
        let paths = ctx_paths(&home);
        let cx =
            HomeCtx { paths: &paths, home: home.clone(), steam_running: false, hostd_running: false, account: None };
        let root = bathys_steam::paths::discover(&home).unwrap();
        let rec = Recorder::new(&cx, &root);
        let vdf = root.shortcuts_vdf(7);
        assert_eq!(
            rec.form(&vdf).unwrap(),
            home.join(".local/share/Steam/userdata/7/config/shortcuts.vdf").to_str().unwrap()
        );
        let v = rec.variants(&vdf);
        assert!(v.contains(&vdf.to_str().unwrap().to_owned()), "{v:?}");
        assert!(
            v.contains(&home.join(".steam/steam/userdata/7/config/shortcuts.vdf").to_str().unwrap().to_owned()),
            "{v:?}"
        );

        // Steam on another drive, linked into the home folder.
        let t2 = tempfile::tempdir().unwrap();
        let home2 = t2.path().join("h");
        let drive = t2.path().join("drive/Steam");
        std::fs::create_dir_all(drive.join("userdata/9")).unwrap();
        std::fs::create_dir_all(home2.join(".local/share")).unwrap();
        std::os::unix::fs::symlink(&drive, home2.join(".local/share/Steam")).unwrap();
        let paths2 = ctx_paths(&home2);
        let cx2 =
            HomeCtx { paths: &paths2, home: home2.clone(), steam_running: false, hostd_running: false, account: None };
        let root2 = bathys_steam::paths::discover(&home2).unwrap();
        let rec2 = Recorder::new(&cx2, &root2);
        assert_eq!(
            rec2.form(&root2.user_config_dir(9)).unwrap(),
            home2.join(".local/share/Steam/userdata/9/config").to_str().unwrap()
        );
        let planned = plan(&root2, 9, &root2.shortcuts_vdf(9)).unwrap();
        assert_eq!(
            planned,
            [Planned::Dir(root2.user_config_dir(9)), Planned::Vdf(root2.shortcuts_vdf(9))],
            "userdata/9 is there; config/ and the file are not"
        );
    }
}
