// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys home add|remove` (SPEC §8.3, §9.4): write or remove the Bathysphere Home non-Steam
//! shortcut through bathys-steam. Refused while Steam runs (Steam keeps its own copy of the
//! shortcuts and would overwrite the change); Bathysphere never restarts Steam. The appid is
//! recorded in the install manifest (`{shortcut: <appid>}`) and, while hostd is not running, in
//! `state.json` (`homeAppid`; a running hostd learns it from Home's `hello` and from the
//! shortcut's exe).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use bathys_proto::Paths;
use bathys_steam::paths::SteamRoot;
use bathys_steam::shortcuts::{self, ShortcutSpec, HOME_KEY};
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
    let w = shortcuts::upsert_owned_shortcut(&vdf, &ShortcutSpec::home(&exe), false)
        .map_err(|e| Fail::new(EXIT_FAILED, format!("cannot write {}: {e}", vdf.display())))?;
    let manifest = cx.paths.install_manifest_file();
    bathys_doctor::install_manifest::append(&manifest, bathys_doctor::install_manifest::shortcut_entry(w.appid))
        .map_err(|e| {
            Fail::new(
                EXIT_FAILED,
                format!("the shortcut was written, but recording it in {} failed: {e}", manifest.display()),
            )
        })?;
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
    Ok(Done {
        text,
        json: json!({"appid": w.appid, "gameId": w.game_id, "created": w.created, "changed": w.changed,
                     "path": w.path, "backup": w.backup, "notice": STEAM_NOTICE}),
    })
}

/// `bathys home remove`.
pub fn remove(cx: &HomeCtx) -> Result<Done, Fail> {
    if cx.steam_running {
        return Err(Fail::new(EXIT_REFUSED, RUNNING_REFUSAL));
    }
    let (root, accounts) = root_and_accounts(cx)?;
    let targets: Vec<u32> = match cx.account {
        Some(_) => vec![pick_account(cx, &root, &accounts)?],
        None => accounts,
    };
    let mut removed = Vec::new();
    for a in targets {
        let vdf = root.shortcuts_vdf(a);
        if !vdf.exists() {
            continue;
        }
        match shortcuts::remove_owned_shortcut(&vdf, HOME_KEY, false) {
            Ok(Some(w)) => removed.push(w),
            Ok(None) => {}
            Err(e) => return Err(Fail::new(EXIT_FAILED, format!("cannot update {}: {e}", vdf.display()))),
        }
    }
    let manifest = cx.paths.install_manifest_file();
    for w in &removed {
        bathys_doctor::install_manifest::remove(&manifest, &bathys_doctor::install_manifest::shortcut_entry(w.appid))
            .map_err(|e| {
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
                     "notice": STEAM_NOTICE}),
    })
}
