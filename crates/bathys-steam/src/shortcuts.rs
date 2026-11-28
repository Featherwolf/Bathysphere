// SPDX-License-Identifier: GPL-2.0-or-later
//! Non-Steam shortcuts in `<root>/userdata/<accountid>/config/shortcuts.vdf` (binary KeyValues).
//!
//! # Field set
//!
//! Each shortcut is a map under the top-level `shortcuts` map, keyed `"0"`, `"1"`, … The field
//! names are those of Steam's `clientdll/usershortcuts.cpp`, as found in the stable Linux
//! `steamclient.so` (client 1794536281; strings `AppID AppName Exe StartDir Icon ShortcutPath
//! LaunchOptions IsHidden AllowDesktopConfig AllowOverlay OpenVR Devkit DevkitGameID
//! DevkitOverrideAppID LastPlayTime FlatpakAppID SortAs tags`). Steam's KeyValues lookups are
//! case-insensitive and files on disk commonly spell some of them `appid`, `icon` and `sortas`;
//! this module reads any spelling, keeps the spelling it finds when updating, and writes the
//! on-disk spellings for new entries. Integer fields are type `0x02`, the rest `0x01`, `tags` is
//! a map of `"0"`, `"1"`, … to strings.
//!
//! # App id
//!
//! [`shortcut_appid`]: `crc32(Exe + AppName) | 0x80000000`, where `Exe` is the stored (quoted)
//! value. This is the convention of Steam-ROM-Manager and BoilR, which Steam honours when the file
//! carries the `appid` field; Steam itself only requires the high "local app id" bit (its client
//! logs "k_unLocalAppIDFlag not set" and "sanitize shortcut app id" otherwise). The 64-bit game id
//! used by `steam://rungameid/` is [`shortcut_game_id`]: `(appid << 32) | 0x02000000` (`CGameID`
//! with type 2 = shortcut in bits 24..31).
//!
//! # Ownership
//!
//! Bathysphere only ever changes or removes shortcuts it created. Ours are identified by a
//! launch-option token **`--bathys-shortcut=<key>`** (e.g. `--bathys-shortcut=home` for the Home
//! app); `<key>` matches `^[a-z0-9-]{1,32}$`. Every shortcut we write also carries the tag
//! [`DEFAULT_TAG`] (`Bathysphere`) so users can see it in a collection, but the tag alone does not
//! make a shortcut ours: only the token does. A shortcut without the token is never modified,
//! renumbered or removed, and when we remove ours the other entries keep their keys and bytes.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::{Error, Result};
use crate::fsutil::{atomic_write, backup_once, read_bounded};
use crate::vdf::binary::{Document, Map, Value};

/// Launch-option token prefix that marks a shortcut as Bathysphere's.
pub const OWNER_TOKEN_PREFIX: &str = "--bathys-shortcut=";
/// Tag added to every shortcut Bathysphere writes.
pub const DEFAULT_TAG: &str = "Bathysphere";
/// Key of the Home app shortcut.
pub const HOME_KEY: &str = "home";
/// High bit that marks a local (shortcut) app id.
pub const LOCAL_APPID_FLAG: u32 = 0x8000_0000;
/// `CGameID` type bits for a shortcut (type 2 in bits 24..31).
pub const SHORTCUT_GAMEID_TYPE: u64 = 0x0200_0000;
/// Largest `shortcuts.vdf` we read.
pub const MAX_SHORTCUTS_FILE: u64 = 32 * 1024 * 1024;
/// Suffix of the backup next to `shortcuts.vdf`: the file as it was before Bathysphere first
/// changed it (written once, never replaced; see [`upsert_owned_shortcut`]).
pub const BACKUP_SUFFIX: &str = ".bathysphere-backup";

/// `crc32(exe + app_name) | 0x80000000`, with `exe` exactly as stored (including quotes).
pub fn shortcut_appid(exe: &str, app_name: &str) -> u32 {
    let mut h = crc32fast::Hasher::new();
    h.update(exe.as_bytes());
    h.update(app_name.as_bytes());
    h.finalize() | LOCAL_APPID_FLAG
}

/// The 64-bit game id of a shortcut: `(appid << 32) | 0x02000000`.
pub fn shortcut_game_id(appid: u32) -> u64 {
    (u64::from(appid) << 32) | SHORTCUT_GAMEID_TYPE
}

/// True if `appid` is in the shortcut (local) range.
pub fn is_shortcut_appid(appid: u32) -> bool {
    appid & LOCAL_APPID_FLAG != 0
}

/// Quote a path the way Steam stores `Exe` and `StartDir`: `"<path>"`. Paths containing `"`
/// or NUL, or that are not UTF-8, are rejected.
pub fn quote_path(p: &Path) -> Result<String> {
    let s = p.to_str().ok_or_else(|| Error::InvalidArgument(format!("path is not UTF-8: {}", p.display())))?;
    if s.contains('"') {
        return Err(Error::InvalidArgument(format!("path contains a quote: {s}")));
    }
    no_nul("path", s)?;
    Ok(format!("\"{s}\""))
}

/// Binary KeyValues strings are NUL-terminated: an embedded NUL would end the string early and
/// make Steam read the rest of the entry as garbage (corrupting the whole file).
fn no_nul(what: &str, s: &str) -> Result<()> {
    if s.contains('\0') {
        return Err(Error::InvalidArgument(format!("{what} contains a NUL byte")));
    }
    Ok(())
}

/// True if `key` is a valid ownership key.
pub fn valid_owner_key(key: &str) -> bool {
    (1..=32).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The ownership key in a launch-option string, if it carries our token.
pub fn owner_key_of(launch_options: &str) -> Option<String> {
    launch_options
        .split_whitespace()
        .find_map(|t| t.strip_prefix(OWNER_TOKEN_PREFIX))
        .filter(|k| valid_owner_key(k))
        .map(str::to_owned)
}

/// A typed view of one shortcut entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Shortcut {
    /// Key of the entry inside the `shortcuts` map (`"0"`, `"1"`, …).
    pub entry_key: String,
    /// App id: the stored `appid` field, or computed with [`shortcut_appid`] when absent.
    pub appid: u32,
    /// Whether `appid` was stored in the file (false: computed).
    pub appid_stored: bool,
    /// `AppName`.
    pub app_name: String,
    /// `Exe`, as stored (usually quoted).
    pub exe: String,
    /// `StartDir`, as stored (usually quoted).
    pub start_dir: String,
    /// `icon`.
    pub icon: String,
    /// `ShortcutPath`.
    pub shortcut_path: String,
    /// `LaunchOptions`.
    pub launch_options: String,
    /// `IsHidden`.
    pub is_hidden: bool,
    /// `AllowDesktopConfig`.
    pub allow_desktop_config: bool,
    /// `AllowOverlay`.
    pub allow_overlay: bool,
    /// `OpenVR`.
    pub open_vr: bool,
    /// `Devkit`.
    pub devkit: bool,
    /// `DevkitGameID`.
    pub devkit_game_id: String,
    /// `DevkitOverrideAppID`.
    pub devkit_override_app_id: u32,
    /// `LastPlayTime`, Unix seconds (0 = never).
    pub last_play_time: u32,
    /// `FlatpakAppID`.
    pub flatpak_app_id: String,
    /// `sortas`.
    pub sort_as: String,
    /// `tags` values in order.
    pub tags: Vec<String>,
    /// Our ownership key if the entry carries the `--bathys-shortcut=` token.
    pub owner_key: Option<String>,
}

impl Shortcut {
    /// `steam://rungameid/` id of this shortcut.
    pub fn game_id(&self) -> u64 {
        shortcut_game_id(self.appid)
    }

    /// True if Bathysphere created this shortcut.
    pub fn is_ours(&self) -> bool {
        self.owner_key.is_some()
    }

    fn from_map(entry_key: &str, m: &Map) -> Self {
        let s = |k: &str| m.get_string(k).unwrap_or_default();
        let b = |k: &str| m.get_integer(k).is_some_and(|v| v != 0);
        let u = |k: &str| m.get_integer(k).map(|v| v as u32).unwrap_or(0);
        let exe = s("Exe");
        let app_name = s("AppName");
        let stored = m.get_integer("appid").map(|v| v as u32).filter(|&v| v != 0);
        let launch_options = s("LaunchOptions");
        Shortcut {
            entry_key: entry_key.to_owned(),
            appid: stored.unwrap_or_else(|| shortcut_appid(&exe, &app_name)),
            appid_stored: stored.is_some(),
            owner_key: owner_key_of(&launch_options),
            app_name,
            exe,
            start_dir: s("StartDir"),
            icon: s("icon"),
            shortcut_path: s("ShortcutPath"),
            launch_options,
            is_hidden: b("IsHidden"),
            allow_desktop_config: b("AllowDesktopConfig"),
            allow_overlay: b("AllowOverlay"),
            open_vr: b("OpenVR"),
            devkit: b("Devkit"),
            devkit_game_id: s("DevkitGameID"),
            devkit_override_app_id: u("DevkitOverrideAppID"),
            last_play_time: u("LastPlayTime"),
            flatpak_app_id: s("FlatpakAppID"),
            sort_as: s("sortas"),
            tags: m
                .get_map("tags")
                .map(|t| t.entries.iter().filter_map(|e| e.value.as_string_lossy()).collect())
                .unwrap_or_default(),
        }
    }
}

/// What Bathysphere wants one of its shortcuts to look like.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutSpec {
    /// Ownership key (`^[a-z0-9-]{1,32}$`), e.g. [`HOME_KEY`].
    pub key: String,
    /// `AppName` shown in the library.
    pub app_name: String,
    /// Program to run (stored quoted).
    pub exe: PathBuf,
    /// Working directory; defaults to the exe's directory.
    pub start_dir: Option<PathBuf>,
    /// Launch options *without* the ownership token (it is appended).
    pub launch_options: String,
    /// Icon file for the library, if any.
    pub icon: Option<PathBuf>,
    /// Tags to ensure (user-added tags are kept). [`DEFAULT_TAG`] is always added.
    pub tags: Vec<String>,
    /// `AllowOverlay`.
    pub allow_overlay: bool,
    /// `AllowDesktopConfig`.
    pub allow_desktop_config: bool,
}

impl ShortcutSpec {
    /// The Bathysphere Home app: `bathys-overlay --mode home`, named "Bathysphere".
    pub fn home(overlay_exe: impl Into<PathBuf>) -> Self {
        ShortcutSpec {
            key: HOME_KEY.to_owned(),
            app_name: "Bathysphere".to_owned(),
            exe: overlay_exe.into(),
            start_dir: None,
            launch_options: "--mode home".to_owned(),
            icon: None,
            tags: vec![DEFAULT_TAG.to_owned()],
            allow_overlay: true,
            allow_desktop_config: true,
        }
    }

    fn launch_options_with_token(&self) -> String {
        let base: Vec<&str> =
            self.launch_options.split_whitespace().filter(|t| !t.starts_with(OWNER_TOKEN_PREFIX)).collect();
        let mut s = base.join(" ");
        if !s.is_empty() {
            s.push(' ');
        }
        s.push_str(OWNER_TOKEN_PREFIX);
        s.push_str(&self.key);
        s
    }
}

/// Result of [`ShortcutsFile::upsert_owned`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Upsert {
    /// App id of our shortcut.
    pub appid: u32,
    /// A new entry was created.
    pub created: bool,
    /// The document changed.
    pub changed: bool,
}

/// An in-memory `shortcuts.vdf`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutsFile {
    doc: Document,
}

impl Default for ShortcutsFile {
    fn default() -> Self {
        Self { doc: Document::empty_shortcuts() }
    }
}

impl ShortcutsFile {
    /// Parse file bytes. Empty input yields an empty shortcuts document. A top-level
    /// `shortcuts` entry that is not a map is an error (adding a second `shortcuts` map next to
    /// it would leave Steam reading the first one).
    pub fn from_bytes(bytes: &[u8]) -> std::result::Result<Self, crate::vdf::binary::BinaryError> {
        if bytes.is_empty() {
            return Ok(Self::default());
        }
        let doc = Document::parse(bytes)?;
        if doc.root.get("shortcuts").is_some_and(|v| v.as_map().is_none()) {
            return Err(crate::vdf::binary::BinaryError { offset: 0, message: "`shortcuts` is not a map".into() });
        }
        Ok(Self { doc })
    }

    /// Load from disk; a missing file yields an empty document.
    pub fn load(path: &Path) -> Result<Self> {
        match read_bounded(path, MAX_SHORTCUTS_FILE) {
            Ok(bytes) => Self::from_bytes(&bytes).map_err(|source| Error::BinaryVdf { path: path.to_owned(), source }),
            Err(Error::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    /// The underlying document.
    pub fn document(&self) -> &Document {
        &self.doc
    }

    /// Serialize (byte-exact for an unmodified parsed file).
    pub fn to_bytes(&self) -> Vec<u8> {
        self.doc.to_bytes()
    }

    fn shortcuts_map(&self) -> Option<&Map> {
        self.doc.root.get_map("shortcuts")
    }

    fn shortcuts_map_mut(&mut self) -> &mut Map {
        if self.doc.root.get_map("shortcuts").is_none() {
            self.doc.root.push("shortcuts", Value::Map(Map::new()));
        }
        self.doc.root.get_map_mut("shortcuts").expect("just ensured")
    }

    /// All shortcuts in file order.
    pub fn list(&self) -> Vec<Shortcut> {
        self.shortcuts_map()
            .map(|m| {
                m.entries
                    .iter()
                    .filter_map(|e| e.value.as_map().map(|sm| Shortcut::from_map(&e.key_lossy(), sm)))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Our shortcut with this ownership key, if present.
    pub fn find_owned(&self, key: &str) -> Option<Shortcut> {
        self.list().into_iter().find(|s| s.owner_key.as_deref() == Some(key))
    }

    /// Create or update our shortcut for `spec.key`. Other shortcuts are untouched. On update the
    /// existing app id is kept (so artwork and collections stay attached) and fields Steam or the
    /// user manage (`IsHidden`, `LastPlayTime`, `OpenVR`, extra tags, …) are preserved.
    pub fn upsert_owned(&mut self, spec: &ShortcutSpec) -> Result<Upsert> {
        if !valid_owner_key(&spec.key) {
            return Err(Error::InvalidArgument(format!("invalid shortcut key {:?}", spec.key)));
        }
        if spec.app_name.is_empty() {
            return Err(Error::InvalidArgument("shortcut name must not be empty".into()));
        }
        no_nul("shortcut name", &spec.app_name)?;
        no_nul("launch options", &spec.launch_options)?;
        for t in &spec.tags {
            no_nul("tag", t)?;
        }
        let exe = quote_path(&spec.exe)?;
        let start_dir = match &spec.start_dir {
            Some(d) => quote_path(d)?,
            None => quote_path(spec.exe.parent().unwrap_or(Path::new("/")))?,
        };
        let icon = match &spec.icon {
            Some(i) => {
                let s = i.to_str().ok_or_else(|| Error::InvalidArgument("icon path is not UTF-8".into()))?;
                no_nul("icon path", s)?;
                s.to_owned()
            }
            None => String::new(),
        };
        let launch = spec.launch_options_with_token();
        let mut tags: Vec<String> = Vec::new();
        for t in std::iter::once(DEFAULT_TAG.to_owned()).chain(spec.tags.iter().cloned()) {
            if !tags.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                tags.push(t);
            }
        }

        let existing = self.find_owned(&spec.key);
        let used: Vec<u32> =
            self.list().iter().filter(|s| s.owner_key.as_deref() != Some(&spec.key)).map(|s| s.appid).collect();
        let before = self.doc.clone();
        let map = self.shortcuts_map_mut();

        let fresh_appid = || {
            let mut appid = shortcut_appid(&exe, &spec.app_name);
            let mut salt = 1u32;
            while used.contains(&appid) {
                appid = shortcut_appid(&format!("{exe}{salt}"), &spec.app_name);
                salt += 1;
            }
            appid
        };
        let (entry_key, appid, created) = match existing {
            Some(s) if is_shortcut_appid(s.appid) => (s.entry_key, s.appid, false),
            // Our entry carries an id without the local-app bit: Steam would replace it ("sanitize
            // shortcut app id ... k_unLocalAppIDFlag not set"), so give it a valid one now.
            Some(s) => (s.entry_key, fresh_appid(), false),
            None => {
                let appid = fresh_appid();
                let next = map
                    .entries
                    .iter()
                    .filter_map(|e| std::str::from_utf8(&e.key).ok()?.parse::<u64>().ok())
                    .max()
                    .map(|m| m + 1)
                    .unwrap_or(map.entries.len() as u64);
                let mut m = Map::new();
                m.push("appid", Value::Int32(appid as i32));
                m.push("AppName", Value::string(""));
                m.push("Exe", Value::string(""));
                m.push("StartDir", Value::string(""));
                m.push("icon", Value::string(""));
                m.push("ShortcutPath", Value::string(""));
                m.push("LaunchOptions", Value::string(""));
                m.push("IsHidden", Value::Int32(0));
                m.push("AllowDesktopConfig", Value::Int32(1));
                m.push("AllowOverlay", Value::Int32(1));
                m.push("OpenVR", Value::Int32(0));
                m.push("Devkit", Value::Int32(0));
                m.push("DevkitGameID", Value::string(""));
                m.push("DevkitOverrideAppID", Value::Int32(0));
                m.push("LastPlayTime", Value::Int32(0));
                m.push("FlatpakAppID", Value::string(""));
                m.push("sortas", Value::string(""));
                m.push("tags", Value::Map(Map::new()));
                let key = next.to_string();
                map.push(&key, Value::Map(m));
                (key, appid, true)
            }
        };

        let entry = map
            .entries
            .iter_mut()
            .find(|e| e.key == entry_key.as_bytes())
            .and_then(|e| e.value.as_map_mut())
            .expect("entry exists");
        // Store the id we report, so artwork and `steam://rungameid/` use what Steam uses.
        if entry.get_integer("appid").map(|v| v as u32) != Some(appid) {
            if entry.get("appid").is_some() {
                entry.set("appid", Value::Int32(appid as i32));
            } else {
                entry
                    .entries
                    .insert(0, crate::vdf::binary::Entry { key: b"appid".to_vec(), value: Value::Int32(appid as i32) });
            }
        }
        entry.set("AppName", Value::string(&spec.app_name));
        entry.set("Exe", Value::string(&exe));
        entry.set("StartDir", Value::string(&start_dir));
        if spec.icon.is_some() || created {
            entry.set("icon", Value::string(&icon));
        }
        entry.set("LaunchOptions", Value::string(&launch));
        entry.set("AllowOverlay", Value::Int32(i32::from(spec.allow_overlay)));
        entry.set("AllowDesktopConfig", Value::Int32(i32::from(spec.allow_desktop_config)));
        if entry.get_map("tags").is_none() {
            entry.set("tags", Value::Map(Map::new()));
        }
        let tag_map = entry.get_map_mut("tags").expect("ensured");
        for t in &tags {
            let present =
                tag_map.entries.iter().any(|e| e.value.as_string_lossy().is_some_and(|v| v.eq_ignore_ascii_case(t)));
            if !present {
                let next = tag_map
                    .entries
                    .iter()
                    .filter_map(|e| std::str::from_utf8(&e.key).ok()?.parse::<u64>().ok())
                    .max()
                    .map(|m| m + 1)
                    .unwrap_or(0);
                tag_map.push(&next.to_string(), Value::string(t));
            }
        }
        let changed = self.doc != before;
        Ok(Upsert { appid, created, changed })
    }

    /// Remove our shortcut with this key (every entry carrying `--bathys-shortcut=<key>`, in
    /// case it was duplicated). Returns the first one's app id, or `None` if there was none.
    /// Shortcuts without our token are never removed.
    pub fn remove_owned(&mut self, key: &str) -> Option<u32> {
        let target = self.find_owned(key)?;
        let map = self.shortcuts_map_mut();
        map.entries.retain(|e| {
            let ours = e
                .value
                .as_map()
                .is_some_and(|m| m.get_string("LaunchOptions").and_then(|l| owner_key_of(&l)).as_deref() == Some(key));
            !ours
        });
        Some(target.appid)
    }
}

/// Outcome of writing `shortcuts.vdf`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShortcutWrite {
    /// App id of our shortcut.
    pub appid: u32,
    /// Its `steam://rungameid/` id, as a decimal string (it does not fit in a JS number).
    pub game_id: String,
    /// A new entry was created.
    pub created: bool,
    /// Whether the file was rewritten (false when it already matched).
    pub changed: bool,
    /// The file.
    pub path: PathBuf,
    /// The backup of the file as it was before Bathysphere's first change, when this write
    /// created it (`None` when there was no file, or a backup was already there: the first one
    /// is kept, and a file at that path Bathysphere did not make is never replaced). The caller
    /// records a created backup in the install manifest.
    pub backup: Option<PathBuf>,
    /// Steam was running during the write.
    pub steam_running: bool,
    /// Human-readable warning, set when Steam was running.
    pub warning: Option<String>,
}

const RUNNING_WARNING: &str = "Steam is running: it keeps its own copy of the shortcuts and may overwrite this change \
when it next saves them. Restart Steam to load the change (or make it while Steam is closed).";

/// Path of the backup we keep next to `shortcuts.vdf`.
pub fn backup_path(shortcuts_vdf: &Path) -> PathBuf {
    let mut name = shortcuts_vdf.file_name().unwrap_or_default().to_os_string();
    name.push(BACKUP_SUFFIX);
    shortcuts_vdf.with_file_name(name)
}

/// Write `file` to `path`. Before the first change, the file as it was is copied to
/// [`backup_path`]; later writes keep that first backup, and nothing is written there when
/// anything (a file Bathysphere did not make, a directory, or a symlink, which is never followed)
/// is already at that path. Returns the backup path when this write created it.
fn write_file(path: &Path, file: &ShortcutsFile) -> Result<Option<PathBuf>> {
    let dir = path.parent().ok_or_else(|| Error::InvalidArgument(format!("{} has no parent", path.display())))?;
    std::fs::create_dir_all(dir).map_err(|e| Error::io("create dir", dir, e))?;
    let backup = backup_path(path);
    let created = backup_once(path, &backup)?;
    atomic_write(path, &file.to_bytes())?;
    Ok(created.then_some(backup))
}

/// Load `path`, create or update our shortcut, and write it back atomically (temp file, fsync,
/// rename); the first change copies the file as it was to [`backup_path`] (kept from then on).
/// Nothing is written if the file already matches. `steam_running` is reported back with a warning, because Steam may
/// overwrite the file with its in-memory copy.
pub fn upsert_owned_shortcut(path: &Path, spec: &ShortcutSpec, steam_running: bool) -> Result<ShortcutWrite> {
    let mut file = ShortcutsFile::load(path)?;
    let up = file.upsert_owned(spec)?;
    let backup = if up.changed || !path.exists() { write_file(path, &file)? } else { None };
    Ok(ShortcutWrite {
        appid: up.appid,
        game_id: shortcut_game_id(up.appid).to_string(),
        created: up.created,
        changed: up.changed || backup.is_some(),
        path: path.to_owned(),
        backup,
        steam_running,
        warning: (steam_running && up.changed).then(|| RUNNING_WARNING.to_owned()),
    })
}

/// Remove our shortcut `key` from `path` (same write rules as [`upsert_owned_shortcut`]).
/// `Ok(None)` if there was no such shortcut (the file is not touched).
pub fn remove_owned_shortcut(path: &Path, key: &str, steam_running: bool) -> Result<Option<ShortcutWrite>> {
    let mut file = ShortcutsFile::load(path)?;
    let Some(appid) = file.remove_owned(key) else { return Ok(None) };
    let backup = write_file(path, &file)?;
    Ok(Some(ShortcutWrite {
        appid,
        game_id: shortcut_game_id(appid).to_string(),
        created: false,
        changed: true,
        path: path.to_owned(),
        backup,
        steam_running,
        warning: steam_running.then(|| RUNNING_WARNING.to_owned()),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appid_and_game_id() {
        // crc32("\"/usr/bin/foo\"" + "Foo") computed independently with zlib.crc32.
        let id = shortcut_appid("\"/usr/bin/foo\"", "Foo");
        assert!(is_shortcut_appid(id));
        assert_eq!(shortcut_game_id(id) >> 32, u64::from(id));
        assert_eq!(shortcut_game_id(id) & 0xFFFF_FFFF, 0x0200_0000);
        // Reference value: crc32(b"abc") = 0x352441c2.
        assert_eq!(shortcut_appid("ab", "c"), 0x352441c2 | 0x8000_0000);
    }

    #[test]
    fn owner_token_parsing() {
        assert_eq!(owner_key_of("--mode home --bathys-shortcut=home").as_deref(), Some("home"));
        assert_eq!(owner_key_of("--bathys-shortcut=Home"), None);
        assert_eq!(owner_key_of("--bathys-shortcut="), None);
        assert_eq!(owner_key_of("-x --bathys-shortcutx=home"), None);
        let spec = ShortcutSpec {
            launch_options: "--mode home --bathys-shortcut=old".into(),
            ..ShortcutSpec::home("/x/bathys-overlay")
        };
        assert_eq!(spec.launch_options_with_token(), "--mode home --bathys-shortcut=home");
    }
}
