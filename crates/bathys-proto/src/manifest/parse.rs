// SPDX-License-Identifier: MIT
//! Validating parser for `manifest.json` and its error types.
//!
//! The parser walks the JSON value by hand so that every problem carries the exact field path
//! (`contributes.panels[1].id`) and a reason, and so that all problems are reported at once.

use std::collections::HashSet;
use std::fmt;

use serde::Serialize;
use serde_json::{Map, Value};

use super::*;
use crate::rules;

/// Maximum size of a manifest (compact JSON). Keeps the runtime `init` line (§5.2, 1 MiB) bounded.
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Maximum length of `version` and `api` strings.
pub const MAX_VERSION_CHARS: usize = 64;

/// `homeRead` paths start with one of these (§3.2).
pub const HOME_READ_PREFIXES: &[&str] = &[".config/", ".cache/", ".local/share/"];

/// `homeRead` paths at or below these are refused (whole segments, ASCII case-insensitive, §3.2).
pub const HOME_READ_DENYLIST: &[&str] = &[
    ".local/share/keyrings",
    ".local/share/kwalletd",
    ".local/share/Steam",
    ".local/share/bathysphere",
    ".cache/bathysphere",
    ".config/bathysphere",
    ".config/chromium",
    ".config/google-chrome",
    ".config/BraveSoftware",
    ".config/vivaldi",
    ".config/opera",
    ".config/microsoft-edge",
    ".cache/mozilla",
    ".config/gh",
    ".config/rclone",
    ".config/heroic",
    ".config/legendary",
    ".config/lutris",
    ".local/share/lutris",
    ".config/sunshine",
    ".config/Moonlight Game Streaming Project",
    ".config/chiaki",
    ".config/kdeconnect",
    ".config/discord",
    ".config/obs-studio",
    ".local/share/PrismLauncher",
    ".local/share/TelegramDesktop",
    ".config/keepassxc",
    ".config/Bitwarden",
    ".config/1Password",
    ".config/filezilla",
    ".config/remmina",
    ".local/share/remmina",
    ".local/share/klipper",
    ".config/Code",
    ".config/VSCodium",
    ".cache/chromium",
    ".cache/google-chrome",
    ".cache/BraveSoftware",
    ".config/syncthing",
    ".local/state/syncthing",
    ".config/gcloud",
    ".config/Nextcloud",
    ".config/Slack",
    ".config/Signal",
    ".config/Element",
    ".local/share/heroic",
];

/// `homeRead` paths with a segment of one of these names are refused wherever it stands (shell
/// histories and the recent-files list, §3.2).
pub const HOME_READ_DENIED_NAMES: &[&str] = &["fish_history", "recently-used.xbel"];

/// Characters after which a denylisted segment still matches (`/etc/shadow-`,
/// `.config/google-chrome-beta`, `.config/chromium.bak`, `recently-used.xbel~`, §3.2).
pub const DENYLIST_SUFFIX_CHARS: &[char] = &['-', '_', '.', '~'];

/// Does path segment `seg` match the denylisted segment `denied`: equal, or `denied` followed by
/// one of [`DENYLIST_SUFFIX_CHARS`] and anything?
fn matches_denied_segment(seg: &str, denied: &str, case_insensitive: bool) -> bool {
    let (seg, denied) =
        if case_insensitive { (seg.to_ascii_lowercase(), denied.to_ascii_lowercase()) } else { (seg.to_owned(), denied.to_owned()) };
    seg == denied || seg.strip_prefix(denied.as_str()).is_some_and(|rest| rest.starts_with(DENYLIST_SUFFIX_CHARS))
}

/// Is `path` at or below the denylist entry `denied`? Whole segments; the entry's last segment
/// also matches with a [`DENYLIST_SUFFIX_CHARS`] suffix.
fn below_denied(path: &str, denied: &str, case_insensitive: bool) -> bool {
    let segs: Vec<&str> = path.split('/').collect();
    let d: Vec<&str> = denied.split('/').collect();
    let eq = |a: &str, b: &str| if case_insensitive { a.eq_ignore_ascii_case(b) } else { a == b };
    let Some((last, head)) = d.split_last() else { return false };
    segs.len() >= d.len()
        && segs.iter().zip(head).all(|(a, b)| eq(a, b))
        && matches_denied_segment(segs[head.len()], last, case_insensitive)
}

/// Substrings of an `envRead` name that refuse it.
const ENV_SECRET_SUBSTRINGS: &[&str] = &["TOKEN", "SECRET", "PASSWORD", "PASSWD", "COOKIE", "CREDENTIAL", "PRIVATE", "APIKEY", "AUTH"];
/// `_`-separated parts of an `envRead` name that refuse it.
const ENV_SECRET_PARTS: &[&str] = &["KEY", "KEYS", "PASS", "PWD", "PIN", "OTP", "SESSION", "SID", "DSN", "CERT", "PROXY"];
/// `envRead` names refused outright.
const ENV_DENIED_NAMES: &[&str] = &["SSH_AUTH_SOCK", "GPG_AGENT_INFO", "KRB5CCNAME", "PWD", "OLDPWD"];

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

/// One step in a [`FieldPath`].
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PathSeg {
    /// Object member.
    Key(String),
    /// Array element.
    Index(usize),
}

/// Location of a problem inside the manifest, e.g. `contributes.panels[1].id`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct FieldPath(Vec<PathSeg>);

impl FieldPath {
    /// The document root.
    pub fn root() -> FieldPath {
        FieldPath(Vec::new())
    }

    /// This path extended by object member `k`.
    pub fn key(&self, k: &str) -> FieldPath {
        let mut v = self.0.clone();
        v.push(PathSeg::Key(k.to_owned()));
        FieldPath(v)
    }

    /// This path extended by array index `i`.
    pub fn index(&self, i: usize) -> FieldPath {
        let mut v = self.0.clone();
        v.push(PathSeg::Index(i));
        FieldPath(v)
    }

    /// The segments.
    pub fn segments(&self) -> &[PathSeg] {
        &self.0
    }

    /// Is this the document root?
    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// RFC 6901 JSON Pointer (`/contributes/panels/1/id`; `""` for the root).
    pub fn pointer(&self) -> String {
        let mut s = String::new();
        for seg in &self.0 {
            s.push('/');
            match seg {
                PathSeg::Key(k) => s.push_str(&k.replace('~', "~0").replace('/', "~1")),
                PathSeg::Index(i) => s.push_str(&i.to_string()),
            }
        }
        s
    }
}

impl fmt::Display for FieldPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_empty() {
            return f.write_str("(root)");
        }
        for (i, seg) in self.0.iter().enumerate() {
            match seg {
                PathSeg::Key(k) if i == 0 => write!(f, "{k}")?,
                PathSeg::Key(k) => write!(f, ".{k}")?,
                PathSeg::Index(n) => write!(f, "[{n}]")?,
            }
        }
        Ok(())
    }
}

impl Serialize for FieldPath {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.to_string())
    }
}

/// What kind of rule a manifest [`Issue`] broke. Serialized in kebab-case (`unknown-field`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IssueKind {
    /// The text is not JSON.
    Syntax,
    /// Wrong JSON type (e.g. a number where a string is required, or `null`).
    Type,
    /// A required field is missing.
    Required,
    /// A field that the manifest format does not define.
    UnknownField,
    /// A string or the whole manifest is too short or too long, or a list is empty where
    /// one entry is required.
    Length,
    /// A list has more entries than allowed.
    TooMany,
    /// A string does not have the required form (id, hostname, path, key, URL, regex ...).
    Pattern,
    /// `version` is not semver 2.0 or `api` is not a semver range.
    Semver,
    /// A number is out of range, or `min`/`max`/`step`/`default` do not fit together.
    Range,
    /// A value outside a fixed set (permission, setting type, event, launch variable, media group,
    /// `tier`, `manifestVersion`, select default).
    Enum,
    /// An id, key, value, host or permission appears twice.
    Duplicate,
    /// The `api` range does not include the host API version.
    Incompatible,
    /// A field requires another one (e.g. non-empty `network` requires permission `network`,
    /// `when` names a toggle setting, an administrator command requires `admin: true`).
    Dependency,
    /// A value the rules refuse even though it is well-formed: a reserved plugin name, a
    /// `homeRead` path on the denylist or with a secret-looking segment, a secret-looking
    /// `envRead` name.
    Forbidden,
    /// A field reserved for later versions (`contributes.themes`).
    Reserved,
    /// A referenced package file does not exist ([`Manifest::check_package_paths`]).
    Missing,
    /// A bug in the validator; should never happen.
    Internal,
}

/// One manifest problem: where, which rule, and a human-readable reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    /// Location.
    pub path: FieldPath,
    /// Rule kind.
    pub kind: IssueKind,
    /// Reason, e.g. "must be 1 to 64 characters (got 70)".
    pub message: String,
}

impl fmt::Display for Issue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.message)
    }
}

/// A manifest failed validation. Holds every problem found, in document order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManifestError {
    /// The problems (never empty).
    pub issues: Vec<Issue>,
}

impl ManifestError {
    pub(crate) fn internal(msg: String) -> ManifestError {
        ManifestError { issues: vec![Issue { path: FieldPath::root(), kind: IssueKind::Internal, message: msg }] }
    }

    /// The problems.
    pub fn issues(&self) -> &[Issue] {
        &self.issues
    }

    /// Is there a problem of `kind` at JSON pointer `pointer`?
    pub fn has(&self, pointer: &str, kind: IssueKind) -> bool {
        self.issues.iter().any(|i| i.kind == kind && i.path.pointer() == pointer)
    }

    /// The `api` range does not include the host API (§3.2: reported as `incompatible`).
    pub fn is_incompatible(&self) -> bool {
        self.issues.iter().any(|i| i.kind == IssueKind::Incompatible)
    }
}

impl fmt::Display for ManifestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.issues.as_slice() {
            [one] => write!(f, "invalid manifest: {one}"),
            many => {
                write!(f, "invalid manifest ({} problems): ", many.len())?;
                for (i, issue) in many.iter().enumerate() {
                    if i > 0 {
                        f.write_str("; ")?;
                    }
                    write!(f, "{issue}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for ManifestError {}

// ---------------------------------------------------------------------------------------------
// Scoped-read rules (shared with hostd's broker)
// ---------------------------------------------------------------------------------------------

/// Does `seg` (one path segment) look like it holds secrets (§3.2): ASCII case-insensitive
/// `token|secret|passw|credential|cookie|auth|session|wallet|keyring|\.pem$|\.key$|^id_[a-z0-9]+|(^|[^a-z])keys?([^a-z]|$)`?
fn secret_segment(seg: &str) -> bool {
    let s = seg.to_ascii_lowercase();
    let b = s.as_bytes();
    if ["token", "secret", "passw", "credential", "cookie", "auth", "session", "wallet", "keyring"].iter().any(|w| s.contains(w)) {
        return true;
    }
    if s.ends_with(".pem") || s.ends_with(".key") {
        return true;
    }
    if s.starts_with("id_") && b.get(3).is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit()) {
        return true;
    }
    let letter = |i: usize| b.get(i).is_some_and(u8::is_ascii_lowercase);
    for (i, _) in s.match_indices("key") {
        if i > 0 && letter(i - 1) {
            continue;
        }
        let j = i + 3;
        if !letter(j) || (b[j] == b's' && !letter(j + 1)) {
            return true;
        }
    }
    false
}

/// Check one `homeRead` path (§3.2). `Err((kind, reason))` with kind [`IssueKind::Pattern`] or
/// [`IssueKind::Forbidden`].
pub fn check_home_read_path(p: &str) -> Result<(), (IssueKind, String)> {
    if p.is_empty() || p.len() > rules::MAX_REL_PATH_LEN {
        return Err((IssueKind::Length, "must be 1 to 256 characters".into()));
    }
    let Some(prefix) = HOME_READ_PREFIXES.iter().find(|pre| p.starts_with(**pre)) else {
        return Err((IssueKind::Pattern, "must start with `.config/`, `.cache/` or `.local/share/`".into()));
    };
    let rest = &p[prefix.len()..];
    if rules::check_rel_path(rest).is_err() {
        return Err((
            IssueKind::Pattern,
            "after the prefix, segments must match [A-Za-z0-9_-][A-Za-z0-9._-]* (no globs, hidden or empty segments)".into(),
        ));
    }
    for denied in HOME_READ_DENYLIST {
        if below_denied(p, denied, true) {
            return Err((IssueKind::Forbidden, format!("`{denied}` and everything below it may not be read")));
        }
    }
    for name in HOME_READ_DENIED_NAMES {
        if p.split('/').any(|seg| matches_denied_segment(seg, name, true)) {
            return Err((IssueKind::Forbidden, format!("`{name}` may not be read")));
        }
    }
    if let Some(seg) = p.split('/').find(|s| secret_segment(s)) {
        return Err((IssueKind::Forbidden, format!("segment `{seg}` looks like it holds secrets")));
    }
    Ok(())
}

/// `systemRead` paths are `/proc/cmdline` or start with one of these (§3.2, Phase H).
pub const SYSTEM_READ_PREFIXES: &[&str] = &["/etc/", "/usr/share/", "/var/lib/", "/run/"];

/// `systemRead` paths at or below these are refused (whole segments, §3.2).
pub const SYSTEM_READ_DENYLIST: &[&str] = &[
    "/etc/shadow",
    "/etc/gshadow",
    "/etc/sudoers",
    "/etc/sudoers.d",
    "/etc/ssh",
    "/etc/NetworkManager",
    "/etc/wireguard",
    "/var/lib/polkit-1",
    "/var/lib/NetworkManager",
    "/var/lib/iwd",
    "/var/lib/bluetooth",
    "/var/lib/systemd",
    "/run/user",
    "/etc/machine-id",
    "/var/lib/dbus/machine-id",
    "/var/lib/AccountsService",
    "/run/NetworkManager",
    "/run/media",
];

/// Check one `systemRead` path (§3.2, Phase H).
pub fn check_system_read_path(p: &str) -> Result<(), (IssueKind, String)> {
    if p.is_empty() || p.len() > rules::MAX_REL_PATH_LEN {
        return Err((IssueKind::Length, "must be 1 to 256 characters".into()));
    }
    if p == "/proc/cmdline" {
        return Ok(());
    }
    let Some(prefix) = SYSTEM_READ_PREFIXES.iter().find(|pre| p.starts_with(**pre)) else {
        return Err((IssueKind::Pattern, "must be `/proc/cmdline` or start with `/etc/`, `/usr/share/`, `/var/lib/` or `/run/`".into()));
    };
    if rules::check_rel_path(&p[prefix.len()..]).is_err() {
        return Err((
            IssueKind::Pattern,
            "after the prefix, segments must match [A-Za-z0-9_-][A-Za-z0-9._-]* (no globs, hidden or empty segments)".into(),
        ));
    }
    let segs: Vec<&str> = p.split('/').collect();
    for denied in SYSTEM_READ_DENYLIST {
        if below_denied(p, denied, false) {
            return Err((IssueKind::Forbidden, format!("`{denied}` and everything below it may not be read")));
        }
    }
    if let Some(seg) = segs.iter().find(|s| secret_segment(s)) {
        return Err((IssueKind::Forbidden, format!("segment `{seg}` looks like it holds secrets")));
    }
    Ok(())
}

/// Check one `envRead` name (§3.2).
pub fn check_env_read_name(n: &str) -> Result<(), (IssueKind, String)> {
    let b = n.as_bytes();
    let syntax = !b.is_empty()
        && b.len() <= 64
        && (b[0].is_ascii_uppercase() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'_');
    if !syntax {
        return Err((IssueKind::Pattern, "must match ^[A-Z_][A-Z0-9_]{0,63}$".into()));
    }
    if let Some(w) = ENV_SECRET_SUBSTRINGS.iter().find(|w| n.contains(**w)) {
        return Err((IssueKind::Forbidden, format!("names containing `{w}` may not be read")));
    }
    if let Some(part) = n.split('_').find(|p| ENV_SECRET_PARTS.contains(p)) {
        return Err((IssueKind::Forbidden, format!("names with a `{part}` part may not be read")));
    }
    if n.ends_with("_URL") || n.ends_with("_URI") {
        return Err((IssueKind::Forbidden, "names ending in `_URL` or `_URI` may not be read".into()));
    }
    if ENV_DENIED_NAMES.contains(&n) {
        return Err((IssueKind::Forbidden, format!("`{n}` may not be read")));
    }
    Ok(())
}

/// Check one `userUnits` name: `^[A-Za-z0-9:_.@-]{1,240}\.(service|socket|timer|path|target|mount)$`.
pub fn check_user_unit(u: &str) -> Result<(), (IssueKind, String)> {
    let ok = u.rsplit_once('.').is_some_and(|(stem, ext)| {
        ["service", "socket", "timer", "path", "target", "mount"].contains(&ext)
            && !stem.is_empty()
            && stem.len() <= 240
            && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b":_.@-".contains(&b))
    });
    if ok {
        Ok(())
    } else {
        Err((
            IssueKind::Pattern,
            "must be a unit name like `foo.service` (^[A-Za-z0-9:_.@-]{1,240}\\.(service|socket|timer|path|target|mount)$)".into(),
        ))
    }
}

/// `launchOptions.args[].value`: `^-[A-Za-z0-9_.=-]{1,32}$`.
fn is_launch_arg(s: &str) -> bool {
    s.strip_prefix('-')
        .is_some_and(|r| !r.is_empty() && r.len() <= 32 && r.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.=-".contains(&b)))
}

// ---------------------------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------------------------

const TOP_LEVEL_FIELDS: &[&str] = &[
    "$schema",
    "manifestVersion",
    "id",
    "name",
    "version",
    "description",
    "authors",
    "license",
    "source",
    "api",
    "main",
    "icon",
    "categories",
    "contributes",
    "permissions",
    "network",
    "media",
    "events",
    "launchOptions",
    "homeRead",
    "envRead",
    "userUnits",
    "systemRead",
    "backend",
    "programs",
    "actions",
    "steamWrites",
    "upstream",
    "look",
    "settings",
    "tier",
];

/// The Phase D top-level fields (§3.2); with `contributes.routes` they need `api` `^1.2`.
const PHASE_D_FIELDS: &[&str] = &["backend", "programs", "actions", "steamWrites", "upstream", "look"];

/// An action type id (§12): `^[a-z0-9]+(\.[a-z0-9-]+)+$`.
fn is_action_type(s: &str) -> bool {
    let (first, rest) = s.split_once('.').unwrap_or((s, ""));
    let part =
        |p: &str, dash: bool| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || (dash && b == b'-'));
    part(first, false) && rest.split('.').all(|p| part(p, true))
}

/// A `contributes.routes` path: `^/[A-Za-z0-9/:._-]{1,127}$` with no `.` or `..` segment, and a
/// first segment that is neither a parameter, which would match every path, nor `bathysphere`,
/// where route pages live (§7.3).
fn is_route_path(s: &str) -> bool {
    s.strip_prefix('/').is_some_and(|r| {
        (1..=127).contains(&r.len())
            && r.bytes().all(|b| b.is_ascii_alphanumeric() || b"/:._-".contains(&b))
            && !r.starts_with(':')
            && r.split('/').next() != Some("bathysphere")
            && !r.split('/').any(|seg| seg == "." || seg == "..")
    })
}

/// A `programs` entry: `/usr/bin/` or the package's `bin/` followed by package-path segments, at
/// most 256 characters.
fn is_program(s: &str) -> bool {
    let rel = s.strip_prefix("/usr/").unwrap_or(s);
    s.len() <= rules::MAX_REL_PATH_LEN && rel.starts_with("bin/") && rules::check_rel_path(rel).is_ok()
}

const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp"];

#[derive(Default)]
struct Ctx {
    issues: Vec<Issue>,
}

/// Result of checking an optional field: `Ok(None)` absent, `Ok(Some(v))` valid, `Err(())` invalid
/// (already reported).
type Opt<T> = Result<Option<T>, ()>;

impl Ctx {
    fn push(&mut self, path: &FieldPath, kind: IssueKind, message: impl Into<String>) {
        self.issues.push(Issue { path: path.clone(), kind, message: message.into() });
    }

    fn type_error(&mut self, path: &FieldPath, expected: &str, found: &Value) {
        self.push(path, IssueKind::Type, format!("expected {expected}, found {}", json_type(found)));
    }

    fn unknown_fields(&mut self, path: &FieldPath, obj: &Map<String, Value>, allowed: &[&str]) {
        for k in obj.keys() {
            if !allowed.contains(&k.as_str()) {
                self.push(&path.key(k), IssueKind::UnknownField, "unknown field (not part of the manifest format)");
            }
        }
    }

    fn required<'v>(&mut self, path: &FieldPath, obj: &'v Map<String, Value>, key: &str) -> Option<&'v Value> {
        let v = obj.get(key);
        if v.is_none() {
            self.push(&path.key(key), IssueKind::Required, "required field is missing");
        }
        v
    }

    fn string<'v>(&mut self, path: &FieldPath, v: &'v Value) -> Option<&'v str> {
        match v {
            Value::String(s) => Some(s),
            other => {
                self.type_error(path, "a string", other);
                None
            }
        }
    }

    fn array<'v>(&mut self, path: &FieldPath, v: &'v Value, max: Option<usize>) -> Option<&'v [Value]> {
        match v {
            Value::Array(a) => {
                if let Some(max) = max {
                    if a.len() > max {
                        self.push(path, IssueKind::TooMany, format!("at most {max} entries allowed (got {})", a.len()));
                    }
                }
                Some(a)
            }
            other => {
                self.type_error(path, "an array", other);
                None
            }
        }
    }

    fn object<'v>(&mut self, path: &FieldPath, v: &'v Value) -> Option<&'v Map<String, Value>> {
        match v {
            Value::Object(o) => Some(o),
            other => {
                self.type_error(path, "an object", other);
                None
            }
        }
    }

    fn boolean(&mut self, path: &FieldPath, v: &Value) -> Option<bool> {
        match v {
            Value::Bool(b) => Some(*b),
            other => {
                self.type_error(path, "a boolean", other);
                None
            }
        }
    }

    fn text(&mut self, path: &FieldPath, v: &Value, min: usize, max: usize) -> Option<String> {
        let s = self.string(path, v)?;
        match rules::check_text(s, min, max) {
            Ok(()) => Some(s.to_owned()),
            Err(reason) => {
                let n = rules::char_len(s);
                let kind = if n < min || n > max { IssueKind::Length } else { IssueKind::Pattern };
                self.push(path, kind, reason);
                None
            }
        }
    }

    fn req_text(&mut self, path: &FieldPath, obj: &Map<String, Value>, key: &str, min: usize, max: usize) -> Option<String> {
        let v = self.required(path, obj, key)?;
        self.text(&path.key(key), v, min, max)
    }

    fn opt_text(&mut self, path: &FieldPath, obj: &Map<String, Value>, key: &str, min: usize, max: usize) -> Opt<String> {
        match obj.get(key) {
            None => Ok(None),
            Some(v) => self.text(&path.key(key), v, min, max).map(Some).ok_or(()),
        }
    }

    fn number(&mut self, path: &FieldPath, v: &Value) -> Option<f64> {
        match v.as_f64() {
            Some(n) if v.is_number() => Some(n),
            _ => {
                self.type_error(path, "a number", v);
                None
            }
        }
    }

    /// A package-relative path ending in one of `exts`, under `assets/` when `assets` is set.
    fn package_path(&mut self, path: &FieldPath, v: &Value, assets: bool, exts: &[&str]) -> Option<String> {
        let s = self.string(path, v)?;
        if let Err(reason) = rules::check_rel_path(s) {
            let kind = if s.is_empty() || s.len() > rules::MAX_REL_PATH_LEN { IssueKind::Length } else { IssueKind::Pattern };
            self.push(path, kind, reason);
            return None;
        }
        if assets && !s.starts_with("assets/") {
            self.push(path, IssueKind::Pattern, "must be a file under `assets/`");
            return None;
        }
        if !s.rsplit_once('.').is_some_and(|(_, ext)| exts.contains(&ext)) {
            self.push(path, IssueKind::Pattern, format!("must end in .{}", exts.join(", .")));
            return None;
        }
        Some(s.to_owned())
    }

    fn opt_package_path(&mut self, path: &FieldPath, obj: &Map<String, Value>, key: &str, exts: &[&str]) -> Opt<String> {
        match obj.get(key) {
            None => Ok(None),
            Some(v) => self.package_path(&path.key(key), v, true, exts).map(Some).ok_or(()),
        }
    }

    /// An `https://` URL of at most 512 characters (`source`, `upstream.repo`).
    fn https_url(&mut self, path: &FieldPath, v: &Value) -> Option<String> {
        let s = self.string(path, v)?;
        if s.len() > rules::MAX_URL_LEN {
            self.push(path, IssueKind::Length, format!("at most {} characters", rules::MAX_URL_LEN));
            None
        } else if rules::is_https_url(s) {
            Some(s.to_owned())
        } else {
            self.push(path, IssueKind::Pattern, "must be an https:// URL");
            None
        }
    }

    /// A list of unique strings, each checked by `check` (which reports its own issues and returns
    /// whether the entry is valid).
    fn unique_strings(
        &mut self,
        path: &FieldPath,
        v: &Value,
        max: usize,
        what: &str,
        mut check: impl FnMut(&mut Ctx, &FieldPath, &str) -> bool,
    ) -> Vec<String> {
        let mut out = Vec::new();
        let Some(items) = self.array(path, v, Some(max)) else { return out };
        let mut seen = HashSet::new();
        for (i, item) in items.iter().enumerate() {
            let ip = path.index(i);
            let Some(s) = self.string(&ip, item) else { continue };
            if !check(self, &ip, s) {
                continue;
            }
            if !seen.insert(s.to_owned()) {
                self.push(&ip, IssueKind::Duplicate, format!("{what} `{s}` listed twice"));
                continue;
            }
            out.push(s.to_owned());
        }
        out
    }
}

fn json_type(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// Why a `name` or author that mixes scripts is refused (UTS #39 Highly Restrictive, §3.2).
const MIXED_SCRIPTS: &str =
    "mixes scripts: use one script (with Latin, Han, kana, Hangul or Bopomofo only in the CJK combinations of UTS #39's Highly Restrictive profile)";
const MIXED_SCRIPTS_IN_A_WORD: &str = "a word mixes scripts: use one script per word (with Latin, Han, kana, Hangul or Bopomofo only in the CJK combinations of UTS #39's Highly Restrictive profile)";

pub(super) fn parse_str(json: &str, rules: &Validation<'_>) -> Result<Manifest, ManifestError> {
    let syntax = |e: serde_json::Error| ManifestError {
        issues: vec![Issue { path: FieldPath::root(), kind: IssueKind::Syntax, message: format!("not valid JSON: {e}") }],
    };
    // Repeated member names are refused (SPEC Conventions): readers that keep different copies
    // would see different manifests.
    if let Some(dup) = crate::strict::find_duplicate_key(json).map_err(syntax)? {
        let name = match dup.segments.last() {
            Some(PathSeg::Key(k)) => k.clone(),
            _ => String::new(),
        };
        let path = FieldPath(dup.segments);
        return Err(ManifestError {
            issues: vec![Issue { path, kind: IssueKind::Duplicate, message: format!("member `{name}` appears twice") }],
        });
    }
    let v: Value = serde_json::from_str(json).map_err(syntax)?;
    parse_value(&v, rules)
}

pub(super) fn parse_value(v: &Value, vr: &Validation<'_>) -> Result<Manifest, ManifestError> {
    let mut c = Ctx::default();
    let root = FieldPath::root();
    let Some(obj) = v.as_object() else {
        c.type_error(&root, "an object", v);
        return Err(ManifestError { issues: c.issues });
    };
    let size = serde_json::to_vec(v).map(|b| b.len()).unwrap_or(usize::MAX);
    if size > MAX_MANIFEST_BYTES {
        c.push(&root, IssueKind::Length, format!("manifest is {size} bytes; at most {MAX_MANIFEST_BYTES} allowed"));
        return Err(ManifestError { issues: c.issues });
    }
    c.unknown_fields(&root, obj, TOP_LEVEL_FIELDS);

    if let Some(s) = obj.get("$schema") {
        c.string(&root.key("$schema"), s);
    }

    // manifestVersion
    if let Some(mv) = c.required(&root, obj, "manifestVersion") {
        let p = root.key("manifestVersion");
        match mv.as_f64() {
            Some(n) if mv.is_number() && n == f64::from(MANIFEST_VERSION) => {}
            Some(_) if mv.is_number() => {
                c.push(&p, IssueKind::Enum, format!("unsupported manifestVersion {mv}; this host reads version {MANIFEST_VERSION}"))
            }
            _ => c.type_error(&p, "the number 1", mv),
        }
    }

    // id
    let id = c.required(&root, obj, "id").and_then(|v| {
        let p = root.key("id");
        let s = c.string(&p, v)?;
        if s.len() > MAX_PLUGIN_ID_LEN {
            c.push(&p, IssueKind::Length, format!("at most {MAX_PLUGIN_ID_LEN} characters (got {})", s.len()));
            return None;
        }
        match PluginId::new(s) {
            Ok(_) if crate::api::is_host_plugin_id(s) => {
                c.push(
                    &p,
                    IssueKind::Forbidden,
                    format!("`{}` and the ids under it are reserved for Bathysphere itself", crate::api::HOST_PLUGIN_ID),
                );
                None
            }
            Ok(id) => Some(id),
            Err(_) => {
                c.push(
                    &p,
                    IssueKind::Pattern,
                    "must be a reverse-DNS id with at least three parts, like `io.github.alice.notes` (^[a-z0-9]+(\\.[a-z0-9-]+){2,}$)",
                );
                None
            }
        }
    });

    let name = c.req_text(&root, obj, "name", 1, MAX_NAME_CHARS).and_then(|n| {
        if rules::is_reserved_name(&n) {
            c.push(
                &root.key("name"),
                IssueKind::Forbidden,
                "names containing `Bathysphere` or `Valve`, or equal to `Steam` (after NFKC and case folding, look-alikes included), are reserved",
            );
            None
        } else if !rules::is_highly_restrictive(&n) {
            c.push(&root.key("name"), IssueKind::Forbidden, MIXED_SCRIPTS);
            None
        } else {
            Some(n)
        }
    });

    // version
    let version = c.required(&root, obj, "version").and_then(|v| {
        let p = root.key("version");
        let s = c.string(&p, v)?;
        if rules::char_len(s) > MAX_VERSION_CHARS {
            c.push(&p, IssueKind::Length, format!("at most {MAX_VERSION_CHARS} characters"));
            return None;
        }
        match semver::Version::parse(s) {
            Ok(ver) => Some(ver),
            Err(e) => {
                c.push(&p, IssueKind::Semver, format!("not a semver 2.0 version like `1.2.0`: {e}"));
                None
            }
        }
    });

    let description = c.req_text(&root, obj, "description", 1, MAX_DESCRIPTION_CHARS);

    // authors
    let mut authors = Vec::new();
    if let Some(v) = obj.get("authors") {
        let p = root.key("authors");
        if let Some(items) = c.array(&p, v, Some(MAX_AUTHORS)) {
            for (i, item) in items.iter().enumerate() {
                let ip = p.index(i);
                if let Some(a) = c.text(&ip, item, 1, MAX_NAME_CHARS) {
                    if rules::is_reserved_author(&a) {
                        c.push(
                            &ip,
                            IssueKind::Forbidden,
                            "authors containing `Bathysphere` or the word `Valve`, or equal to `Steam` (look-alikes included), are reserved",
                        );
                    } else if !rules::is_highly_restrictive_words(&a) {
                        c.push(&ip, IssueKind::Forbidden, MIXED_SCRIPTS_IN_A_WORD);
                    } else {
                        authors.push(a);
                    }
                }
            }
        }
    }

    // license
    let license = obj.get("license").and_then(|v| {
        let p = root.key("license");
        let s = c.string(&p, v)?;
        if rules::is_license_expr(s) {
            Some(s.to_owned())
        } else {
            c.push(&p, IssueKind::Pattern, "must be an SPDX license expression like `MIT` (1 to 64 of [A-Za-z0-9.+:() -])");
            None
        }
    });

    let source = obj.get("source").and_then(|v| c.https_url(&root.key("source"), v));

    // api
    let api = c.required(&root, obj, "api").and_then(|v| {
        let p = root.key("api");
        let s = c.string(&p, v)?;
        if rules::char_len(s) > MAX_VERSION_CHARS {
            c.push(&p, IssueKind::Length, format!("at most {MAX_VERSION_CHARS} characters"));
            return None;
        }
        match semver::VersionReq::parse(s) {
            Ok(req) if req.matches(&crate::HOST_API_VERSION) => Some(req),
            Ok(_) => {
                c.push(&p, IssueKind::Incompatible, format!("range `{s}` does not include host API {}", crate::HOST_API_VERSION));
                None
            }
            Err(e) => {
                c.push(&p, IssueKind::Semver, format!("not a semver range like `^1.1`: {e}"));
                None
            }
        }
    });

    // main
    let main = match obj.get("main") {
        None => Some(DEFAULT_MAIN.to_owned()),
        Some(v) => c.package_path(&root.key("main"), v, false, &["js"]),
    };

    let icon = c.opt_package_path(&root, obj, "icon", IMAGE_EXTS);

    // categories
    let mut categories = Vec::new();
    if let Some(v) = obj.get("categories") {
        categories = c.unique_strings(&root.key("categories"), v, MAX_CATEGORIES, "category", |c, ip, s| {
            let ok = rules::is_category(s);
            if !ok {
                c.push(ip, IssueKind::Pattern, "must match ^[a-z0-9][a-z0-9-]{0,31}$");
            }
            ok
        });
    }

    let contributes = match obj.get("contributes") {
        None => Some(Contributes::default()),
        Some(v) => parse_contributes(&mut c, &root.key("contributes"), v),
    };

    // permissions
    let mut permissions = Vec::new();
    let mut raw_perms: Vec<(usize, String)> = Vec::new();
    if let Some(v) = obj.get("permissions") {
        let p = root.key("permissions");
        if let Some(items) = c.array(&p, v, None) {
            for (i, item) in items.iter().enumerate() {
                let ip = p.index(i);
                let Some(s) = c.string(&ip, item) else { continue };
                raw_perms.push((i, s.to_owned()));
                match Permission::from_name(s) {
                    None => c.push(&ip, IssueKind::Enum, format!("unknown permission `{s}`")),
                    Some(perm) if permissions.contains(&perm) => {
                        c.push(&ip, IssueKind::Duplicate, format!("permission `{s}` listed twice"))
                    }
                    Some(perm) => permissions.push(perm),
                }
            }
        }
    }
    let has_perm = |p: Permission| raw_perms.iter().any(|(_, s)| s == p.as_str());
    let perm_index = |p: Permission| raw_perms.iter().find(|(_, s)| s == p.as_str()).map(|(i, _)| *i);

    // network
    let mut network: Vec<NetworkHost> = Vec::new();
    let mut network_at: Vec<FieldPath> = Vec::new();
    let mut whens: Vec<(FieldPath, String)> = Vec::new();
    let mut network_len = 0;
    if let Some(v) = obj.get("network") {
        let p = root.key("network");
        if let Some(items) = c.array(&p, v, Some(MAX_NETWORK_HOSTS)) {
            network_len = items.len();
            let mut seen = HashSet::new();
            for (i, item) in items.iter().enumerate() {
                let ip = p.index(i);
                let entry = match item {
                    Value::String(s) => match rules::check_hostname(s) {
                        Ok(()) => Some(NetworkHost::host(s.clone())),
                        Err(reason) => {
                            c.push(&ip, IssueKind::Pattern, reason);
                            None
                        }
                    },
                    Value::Object(o) => {
                        c.unknown_fields(&ip, o, &["host", "reason", "when"]);
                        let before = c.issues.len();
                        let host = c.required(&ip, o, "host").and_then(|h| {
                            let hp = ip.key("host");
                            let s = c.string(&hp, h)?;
                            match rules::check_hostname(s) {
                                Ok(()) => Some(s.to_owned()),
                                Err(reason) => {
                                    c.push(&hp, IssueKind::Pattern, reason);
                                    None
                                }
                            }
                        });
                        let reason = c.opt_text(&ip, o, "reason", 1, MAX_REASON_CHARS);
                        let when = match o.get("when") {
                            None => Ok(None),
                            Some(w) => c.string(&ip.key("when"), w).map(|s| Some(s.to_owned())).ok_or(()),
                        };
                        match (host, reason, when) {
                            (Some(host), Ok(reason), Ok(when)) if c.issues.len() == before => {
                                if let Some(w) = &when {
                                    whens.push((ip.key("when"), w.clone()));
                                }
                                Some(NetworkHost { host, reason, when })
                            }
                            _ => None,
                        }
                    }
                    other => {
                        c.type_error(&ip, "a hostname string or an object {host, reason?, when?}", other);
                        None
                    }
                };
                let Some(entry) = entry else { continue };
                if !seen.insert(entry.host.clone()) {
                    let at = if item.is_object() { ip.key("host") } else { ip };
                    c.push(&at, IssueKind::Duplicate, format!("host `{}` listed twice", entry.host));
                    continue;
                }
                network_at.push(ip);
                network.push(entry);
            }
            if !items.is_empty() && !has_perm(Permission::Network) {
                c.push(&p, IssueKind::Dependency, "listing network hosts requires the `network` permission");
            }
        }
    }

    // media
    let mut media = Media::default();
    let mut media_ok = true;
    if let Some(v) = obj.get("media") {
        let p = root.key("media");
        match c.object(&p, v) {
            None => media_ok = false,
            Some(o) => {
                c.unknown_fields(&p, o, &["images", "video"]);
                for (key, video) in [("images", false), ("video", true)] {
                    let Some(list) = o.get(key) else { continue };
                    let lp = p.key(key);
                    let Some(items) = c.array(&lp, list, Some(MAX_MEDIA_ENTRIES)) else {
                        media_ok = false;
                        continue;
                    };
                    let mut seen = HashSet::new();
                    let mut out = Vec::new();
                    for (i, item) in items.iter().enumerate() {
                        let ip = lp.index(i);
                        let Some(s) = c.string(&ip, item) else {
                            media_ok = false;
                            continue;
                        };
                        let src = if s.starts_with('@') {
                            if vr.media_groups.members(s).is_some() {
                                Some(MediaSource::Group(s.to_owned()))
                            } else {
                                c.push(&ip, IssueKind::Enum, format!("unknown media group `{s}` (v1.1 has `{STEAM_MEDIA}`)"));
                                None
                            }
                        } else if video {
                            c.push(&ip, IssueKind::Enum, format!("in v1.1 `video` may contain only `{STEAM_MEDIA}`"));
                            None
                        } else {
                            match rules::check_hostname(s) {
                                Ok(()) => {
                                    if !has_perm(Permission::Network) {
                                        c.push(&ip, IssueKind::Dependency, "a media hostname requires the `network` permission");
                                    }
                                    Some(MediaSource::Host(s.to_owned()))
                                }
                                Err(reason) => {
                                    c.push(&ip, IssueKind::Pattern, reason);
                                    None
                                }
                            }
                        };
                        let Some(src) = src else {
                            media_ok = false;
                            continue;
                        };
                        if !seen.insert(s.to_owned()) {
                            c.push(&ip, IssueKind::Duplicate, format!("`{s}` listed twice"));
                            media_ok = false;
                            continue;
                        }
                        out.push(src);
                    }
                    if video {
                        media.video = out;
                    } else {
                        media.images = out;
                    }
                }
            }
        }
        let total = network_len + media.hosts().len();
        if media_ok && network_len <= MAX_NETWORK_HOSTS && total > MAX_NETWORK_HOSTS {
            c.push(
                &p,
                IssueKind::TooMany,
                format!("`network` entries plus distinct media hostnames number at most {MAX_NETWORK_HOSTS} (got {total})"),
            );
        }
        // A `when`-gated host must not also come in through a media group: the group would load
        // it with the toggle off (a gated media hostname is gated too, see `image_host_allowed`).
        for (n, at) in network.iter().zip(&network_at) {
            let Some(w) = &n.when else { continue };
            for g in media.groups() {
                if vr.media_groups.contains(g, &n.host) {
                    c.push(
                        &at.key("when"),
                        IssueKind::Dependency,
                        format!("`{}` is a member of media group `{g}`, which would load it while `{w}` is off", n.host),
                    );
                }
            }
        }
    }

    // events
    let mut events = Vec::new();
    if let Some(v) = obj.get("events") {
        events = c.unique_strings(&root.key("events"), v, MAX_EVENTS, "event", |c, ip, s| match crate::caps::event_spec(s) {
            Err(_) => {
                c.push(ip, IssueKind::Enum, format!("unknown event `{s}`"));
                false
            }
            Ok(spec) => match spec.permission {
                Some(p) if !has_perm(p) => {
                    c.push(ip, IssueKind::Dependency, format!("event `{s}` requires the `{p}` permission"));
                    false
                }
                _ => true,
            },
        });
    }

    // launchOptions
    let launch_options = obj.get("launchOptions").and_then(|v| parse_launch_options(&mut c, &root.key("launchOptions"), v, vr));
    if obj.contains_key("launchOptions") && !has_perm(Permission::SteamAppsLaunchOptions) {
        c.push(&root.key("launchOptions"), IssueKind::Dependency, "`launchOptions` requires the `steam.apps.launchOptions` permission");
    }

    // homeRead, envRead, userUnits
    let scoped = |c: &mut Ctx, key: &str, max: usize, what: &str, check: fn(&str) -> Result<(), (IssueKind, String)>| -> Vec<String> {
        match obj.get(key) {
            None => Vec::new(),
            Some(v) => c.unique_strings(&root.key(key), v, max, what, |c, ip, s| match check(s) {
                Ok(()) => true,
                Err((kind, reason)) => {
                    c.push(ip, kind, reason);
                    false
                }
            }),
        }
    };
    let home_read = scoped(&mut c, "homeRead", MAX_HOME_READ, "path", check_home_read_path);
    let env_read = scoped(&mut c, "envRead", MAX_ENV_READ, "name", check_env_read_name);
    let user_units = scoped(&mut c, "userUnits", MAX_USER_UNITS, "unit", check_user_unit);
    let system_read = scoped(&mut c, "systemRead", super::MAX_SYSTEM_READ, "path", check_system_read_path);
    for (field, perm) in [
        ("homeRead", Permission::FsHomeRead),
        ("envRead", Permission::SessionEnvRead),
        ("userUnits", Permission::SystemdUserRead),
        ("systemRead", Permission::FsSystemRead),
    ] {
        let listed = obj.get(field).and_then(Value::as_array).is_some_and(|a| !a.is_empty());
        if listed && !has_perm(perm) {
            c.push(&root.key(field), IssueKind::Dependency, format!("`{field}` requires the `{perm}` permission"));
        }
    }
    // Each scoped permission requires its field (and launchOptions its declaration).
    for (perm, field) in [
        (Permission::SteamAppsLaunchOptions, "launchOptions"),
        (Permission::FsHomeRead, "homeRead"),
        (Permission::SessionEnvRead, "envRead"),
        (Permission::SystemdUserRead, "userUnits"),
        (Permission::FsSystemRead, "systemRead"),
    ] {
        let present = match obj.get(field) {
            None => false,
            Some(Value::Array(a)) => !a.is_empty(),
            Some(_) => true,
        };
        if let Some(i) = perm_index(perm) {
            if !present {
                c.push(&root.key("permissions").index(i), IssueKind::Dependency, format!("permission `{perm}` requires `{field}`"));
            }
        }
    }

    // Phase D: backend, programs, actions, steamWrites, upstream
    let backend = obj.get("backend").and_then(|v| c.package_path(&root.key("backend"), v, false, &["py"]));
    let programs = match obj.get("programs") {
        None => Vec::new(),
        Some(v) => c.unique_strings(&root.key("programs"), v, super::MAX_PROGRAMS, "program", |c, ip, s| {
            let ok = is_program(s);
            if !ok {
                c.push(ip, IssueKind::Pattern, "must be a program under `/usr/bin/` or the package's `bin/`");
            }
            ok
        }),
    };
    if obj.get("programs").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) && !obj.contains_key("backend") {
        c.push(&root.key("programs"), IssueKind::Dependency, "`programs` requires `backend`");
    }
    let actions = match obj.get("actions") {
        None => Vec::new(),
        Some(v) => {
            contribution_list(&mut c, &root.key("actions"), v, super::MAX_ACTIONS, &["id", "title", "type", "params"], |c, p, o, id| {
                let title = c.req_text(p, o, "title", 1, MAX_TITLE_CHARS);
                let ty = c.required(p, o, "type").and_then(|t| {
                    let tp = p.key("type");
                    let s = c.string(&tp, t)?;
                    if !is_action_type(s) {
                        c.push(&tp, IssueKind::Pattern, "must be an action type id like `time.ntp-on` (^[a-z0-9]+(\\.[a-z0-9-]+)+$)");
                        return None;
                    }
                    Some(s.to_owned())
                });
                let params = c.required(p, o, "params").and_then(|x| {
                    let pp = p.key("params");
                    let m = c.object(&pp, x)?;
                    let before = c.issues.len();
                    for (k, val) in m.iter().filter(|(_, val)| !val.is_string() && !val.is_number()) {
                        c.type_error(&pp.key(k), "a string or a number", val);
                    }
                    (c.issues.len() == before).then(|| m.clone())
                });
                Some(ActionDecl { id: id?, title: title?, r#type: ty?, params: params? })
            })
        }
    };
    let mut steam_writes = Vec::new();
    if let Some(v) = obj.get("steamWrites") {
        let p = root.key("steamWrites");
        if let Some(items) = c.array(&p, v, Some(super::MAX_STEAM_WRITES)) {
            let mut seen = HashSet::new();
            for (i, item) in items.iter().enumerate() {
                let ip = p.index(i);
                let Some(o) = c.object(&ip, item) else { continue };
                c.unknown_fields(&ip, o, &["method", "background"]);
                let method = c.required(&ip, o, "method").and_then(|m| {
                    let mp = ip.key("method");
                    let s = c.string(&mp, m)?;
                    if !crate::rpc::broker::is_steam_method_name(s) {
                        c.push(&mp, IssueKind::Pattern, "must be a `Namespace.Method` name");
                        None
                    } else if crate::callable::Kind::of(s) != crate::callable::Kind::Write {
                        c.push(&mp, IssueKind::Forbidden, format!("`{s}` is a read or a registration, not a write (§7.2)"));
                        None
                    } else if let Some(r) = crate::callable::method_never(s) {
                        c.push(&mp, IssueKind::Forbidden, r.to_string());
                        None
                    } else if !seen.insert(s.to_owned()) {
                        c.push(&mp, IssueKind::Duplicate, format!("method `{s}` listed twice"));
                        None
                    } else {
                        Some(s.to_owned())
                    }
                });
                let background = match o.get("background") {
                    None => Some(false),
                    Some(b) => c.boolean(&ip.key("background"), b),
                };
                if let (Some(method), Some(background)) = (method, background) {
                    steam_writes.push(SteamWrite { method, background });
                }
            }
            if !items.is_empty() && !has_perm(Permission::SteamShim) {
                c.push(&p, IssueKind::Dependency, "`steamWrites` requires the `steam.shim` permission");
            }
        }
    }
    let upstream = obj.get("upstream").and_then(|v| {
        let p = root.key("upstream");
        let o = c.object(&p, v)?;
        c.unknown_fields(&p, o, &["repo", "commit"]);
        let repo = c.required(&p, o, "repo").and_then(|r| c.https_url(&p.key("repo"), r));
        let commit = c.required(&p, o, "commit").and_then(|x| {
            let xp = p.key("commit");
            let s = c.string(&xp, x)?;
            if !rules::is_lower_hex(s, 40) {
                c.push(&xp, IssueKind::Pattern, "must be 40 lowercase hex characters");
                return None;
            }
            Some(s.to_owned())
        });
        Some(Upstream { repo: repo?, commit: commit? })
    });
    let look = obj.get("look").and_then(|v| match v.as_str() {
        Some("bathysphere") => Some(Look::Bathysphere),
        Some("elements") => Some(Look::Elements),
        _ => {
            c.push(&root.key("look"), IssueKind::Enum, "`look` must be \"bathysphere\" or \"elements\"");
            None
        }
    });
    // Phase D fields need `api` `^1.2`: a range that includes host API 1.1.0 would let a 1.1 host
    // offer the plugin, which it then refuses.
    if api.as_ref().is_some_and(|r| r.matches(&semver::Version::new(1, 1, 0))) {
        let contributes = obj.get("contributes").and_then(Value::as_object);
        let lists = ["routes", "storePageSections"].into_iter().filter(|k| contributes.is_some_and(|o| o.contains_key(*k)));
        let fields: Vec<FieldPath> = PHASE_D_FIELDS.iter().filter(|f| obj.contains_key(**f)).map(|f| root.key(f)).collect();
        for p in fields.into_iter().chain(lists.map(|k| root.key("contributes").key(k))) {
            c.push(&p, IssueKind::Dependency, "Phase D fields need an `api` range without host API 1.1.0, such as `^1.2`");
        }
    }

    // settings
    let mut settings = Vec::new();
    if let Some(v) = obj.get("settings") {
        let p = root.key("settings");
        if let Some(items) = c.array(&p, v, Some(MAX_SETTINGS)) {
            let mut keys = HashSet::new();
            for (i, item) in items.iter().enumerate() {
                if let Some(def) = parse_setting(&mut c, &p.index(i), item, &mut keys) {
                    settings.push(def);
                }
            }
        }
    }
    // `when` names a toggle setting (checked once the settings are known).
    let settings_raw = obj.get("settings").and_then(Value::as_array);
    for (wp, w) in &whens {
        let raw_type = settings_raw.and_then(|items| {
            items.iter().find(|s| s.get("key").and_then(Value::as_str) == Some(w)).and_then(|s| s.get("type")).and_then(Value::as_str)
        });
        if raw_type != Some("toggle") {
            c.push(wp, IssueKind::Dependency, format!("`when` must name a toggle setting of this manifest (`{w}` is not one)"));
        }
    }

    // tier
    let tier = obj.get("tier").and_then(|v| {
        if v.as_str() == Some("sandboxed") {
            Some(Tier::Sandboxed)
        } else {
            c.push(&root.key("tier"), IssueKind::Enum, "`tier` is reserved: absent or \"sandboxed\"");
            None
        }
    });

    if !c.issues.is_empty() {
        return Err(ManifestError { issues: c.issues });
    }
    let (Some(id), Some(name), Some(version), Some(description), Some(api), Some(main), Ok(icon), Some(contributes)) =
        (id, name, version, description, api, main, icon, contributes)
    else {
        return Err(ManifestError::internal("a required field was not reported".into()));
    };
    Ok(Manifest {
        manifest_version: MANIFEST_VERSION,
        id,
        name,
        version,
        description,
        authors,
        license,
        source,
        api,
        main,
        icon,
        categories,
        contributes,
        permissions,
        network,
        media,
        events,
        launch_options,
        home_read,
        env_read,
        user_units,
        system_read,
        backend,
        programs,
        actions,
        steam_writes,
        upstream,
        look,
        settings,
        tier,
    })
}

fn parse_launch_options(c: &mut Ctx, p: &FieldPath, v: &Value, vr: &Validation<'_>) -> Option<LaunchOptionsDecl> {
    let o = c.object(p, v)?;
    c.unknown_fields(p, o, &["vars", "args"]);
    let before = c.issues.len();
    let mut out = LaunchOptionsDecl { vars: Vec::new(), args: Vec::new() };
    let mut total = 0;
    if let Some(list) = o.get("vars") {
        let lp = p.key("vars");
        if let Some(items) = c.array(&lp, list, Some(MAX_LAUNCH_VARS)) {
            total += items.len();
            let mut seen = HashSet::new();
            for (i, item) in items.iter().enumerate() {
                let ip = lp.index(i);
                let Some(vo) = c.object(&ip, item) else { continue };
                c.unknown_fields(&ip, vo, &["name", "values"]);
                let name = c.required(&ip, vo, "name").and_then(|n| {
                    let np = ip.key("name");
                    let s = c.string(&np, n)?;
                    if vr.launch_vars.get(s).is_none() {
                        c.push(&np, IssueKind::Enum, format!("`{s}` is not on the host's launch-variable allowlist"));
                        None
                    } else if !seen.insert(s.to_owned()) {
                        c.push(&np, IssueKind::Duplicate, format!("variable `{s}` listed twice"));
                        None
                    } else {
                        Some(s.to_owned())
                    }
                });
                let values = c.required(&ip, vo, "values").and_then(|x| {
                    let xp = ip.key("values");
                    let s = c.string(&xp, x)?;
                    match compile_values(s) {
                        Ok(_) => Some(s.to_owned()),
                        Err(e) => {
                            let kind = if s.len() > MAX_VALUES_PATTERN_CHARS { IssueKind::Length } else { IssueKind::Pattern };
                            c.push(&xp, kind, e.to_string());
                            None
                        }
                    }
                });
                if let (Some(name), Some(values)) = (name, values) {
                    out.vars.push(LaunchVarDecl { name, values });
                }
            }
        }
    }
    if let Some(list) = o.get("args") {
        let lp = p.key("args");
        if let Some(items) = c.array(&lp, list, Some(MAX_LAUNCH_ARGS)) {
            total += items.len();
            let mut seen = HashSet::new();
            for (i, item) in items.iter().enumerate() {
                let ip = lp.index(i);
                let Some(ao) = c.object(&ip, item) else { continue };
                c.unknown_fields(&ip, ao, &["value"]);
                let value = c.required(&ip, ao, "value").and_then(|x| {
                    let xp = ip.key("value");
                    let s = c.string(&xp, x)?;
                    if !is_launch_arg(s) {
                        c.push(&xp, IssueKind::Pattern, "must match ^-[A-Za-z0-9_.=-]{1,32}$");
                        None
                    } else if !seen.insert(s.to_owned()) {
                        c.push(&xp, IssueKind::Duplicate, format!("argument `{s}` listed twice"));
                        None
                    } else {
                        Some(s.to_owned())
                    }
                });
                if let Some(value) = value {
                    out.args.push(LaunchArgDecl { value });
                }
            }
        }
    }
    if total == 0 && c.issues.len() == before {
        c.push(p, IssueKind::Length, "must declare at least one variable or argument");
    }
    (c.issues.len() == before).then_some(out)
}

/// Validate one contribution list: array of objects with unique valid `id`s.
fn contribution_list<T>(
    c: &mut Ctx,
    path: &FieldPath,
    v: &Value,
    max: usize,
    allowed: &[&str],
    mut build: impl FnMut(&mut Ctx, &FieldPath, &Map<String, Value>, Option<String>) -> Option<T>,
) -> Vec<T> {
    let mut out = Vec::new();
    let Some(items) = c.array(path, v, Some(max)) else { return out };
    let mut seen = HashSet::new();
    for (i, item) in items.iter().enumerate() {
        let ip = path.index(i);
        let Some(obj) = c.object(&ip, item) else { continue };
        c.unknown_fields(&ip, obj, allowed);
        let id = c.required(&ip, obj, "id").and_then(|idv| {
            let idp = ip.key("id");
            let s = c.string(&idp, idv)?;
            if !rules::is_contribution_id(s) {
                c.push(&idp, IssueKind::Pattern, "must match ^[a-z0-9][a-z0-9-]{0,47}$");
                None
            } else if !seen.insert(s.to_owned()) {
                c.push(&idp, IssueKind::Duplicate, format!("id `{s}` is used twice in this list"));
                None
            } else {
                Some(s.to_owned())
            }
        });
        if let Some(x) = build(c, &ip, obj, id) {
            out.push(x);
        }
    }
    out
}

fn parse_contributes(c: &mut Ctx, path: &FieldPath, v: &Value) -> Option<Contributes> {
    let obj = c.object(path, v)?;
    let mut allowed: Vec<&str> = ContributionKind::ALL.iter().map(|k| k.json_name()).collect();
    allowed.push("background");
    allowed.push("themes");
    c.unknown_fields(path, obj, &allowed);
    let before = c.issues.len();
    let mut out = Contributes::default();
    let t = MAX_TITLE_CHARS;
    let max = MAX_CONTRIBUTIONS_PER_KIND;

    if let Some(v) = obj.get("panels") {
        out.panels = contribution_list(c, &path.key("panels"), v, max, &["id", "title", "icon"], |c, p, o, id| {
            let title = c.req_text(p, o, "title", 1, t);
            let icon = c.opt_package_path(p, o, "icon", IMAGE_EXTS);
            Some(PanelDef { id: id?, title: title?, icon: icon.ok()? })
        });
    }
    if let Some(v) = obj.get("gamePageSections") {
        out.game_page_sections = contribution_list(c, &path.key("gamePageSections"), v, max, &["id", "title"], |c, p, o, id| {
            let title = c.req_text(p, o, "title", 1, t);
            Some(GamePageSectionDef { id: id?, title: title? })
        });
    }
    if let Some(v) = obj.get("storePageSections") {
        let keys = &["id", "title", "position"];
        out.store_page_sections = contribution_list(c, &path.key("storePageSections"), v, max, keys, |c, p, o, id| {
            let title = c.req_text(p, o, "title", 1, t);
            let position = match o.get("position") {
                None => Ok(None),
                Some(v) => serde_json::from_value::<StorePosition>(v.clone()).map(Some).map_err(|_| {
                    let msg = "`position` must be topLeft, topCenter, topRight, bottomLeft, bottomCenter or bottomRight";
                    c.push(&p.key("position"), IssueKind::Enum, msg);
                }),
            };
            Some(StorePageSectionDef { id: id?, title: title?, position: position.ok()? })
        });
    }
    if let Some(v) = obj.get("quickAccessTabs") {
        out.quick_access_tabs = contribution_list(c, &path.key("quickAccessTabs"), v, max, &["id", "title", "icon"], |c, p, o, id| {
            let title = c.req_text(p, o, "title", 1, t);
            let icon = c.opt_package_path(p, o, "icon", IMAGE_EXTS);
            Some(QuickAccessTabDef { id: id?, title: title?, icon: icon.ok()? })
        });
    }
    if let Some(v) = obj.get("libraryContextMenu") {
        out.library_context_menu = contribution_list(c, &path.key("libraryContextMenu"), v, max, &["id", "label"], |c, p, o, id| {
            let label = c.req_text(p, o, "label", 1, t);
            Some(MenuEntryDef { id: id?, label: label? })
        });
    }
    if let Some(v) = obj.get("commands") {
        out.commands = contribution_list(c, &path.key("commands"), v, max, &["id", "title"], |c, p, o, id| {
            let title = c.req_text(p, o, "title", 1, t);
            Some(CommandDef { id: id?, title: title? })
        });
    }
    if let Some(v) = obj.get("background") {
        if let Some(b) = c.boolean(&path.key("background"), v) {
            out.background = b;
        }
    }
    if obj.contains_key("themes") {
        c.push(&path.key("themes"), IssueKind::Reserved, "`contributes.themes` is reserved and refused in v1.1");
    }
    if let Some(v) = obj.get("looks") {
        out.looks = contribution_list(c, &path.key("looks"), v, max, &["id", "title", "lut"], |c, p, o, id| {
            let title = c.req_text(p, o, "title", 1, t);
            let lut = c.required(p, o, "lut").and_then(|v| c.package_path(&p.key("lut"), v, true, &["cube"]));
            Some(LookDef { id: id?, title: title?, lut: lut? })
        });
    }
    if let Some(v) = obj.get("instructions") {
        out.instructions =
            contribution_list(c, &path.key("instructions"), v, MAX_INSTRUCTIONS, &["id", "title", "admin", "steps"], parse_instruction);
    }
    if let Some(v) = obj.get("routes") {
        let mut paths = HashSet::new();
        out.routes = contribution_list(c, &path.key("routes"), v, max, &["id", "title", "path"], |c, p, o, id| {
            let title = c.req_text(p, o, "title", 1, t);
            let route = c.required(p, o, "path").and_then(|x| {
                let rp = p.key("path");
                let s = c.string(&rp, x)?;
                if !is_route_path(s) {
                    let why = "must match ^/[A-Za-z0-9/:._-]{1,127}$ without `.` or `..` segments, and start with neither a parameter nor /bathysphere";
                    c.push(&rp, IssueKind::Pattern, why);
                    return None;
                }
                if !paths.insert(s.to_owned()) {
                    c.push(&rp, IssueKind::Duplicate, format!("path `{s}` is used twice"));
                    return None;
                }
                Some(s.to_owned())
            });
            Some(RouteDef { id: id?, title: title?, path: route? })
        });
    }
    (c.issues.len() == before).then_some(out)
}

fn parse_instruction(c: &mut Ctx, p: &FieldPath, o: &Map<String, Value>, id: Option<String>) -> Option<Instruction> {
    let before = c.issues.len();
    let title = c.req_text(p, o, "title", 1, MAX_TITLE_CHARS);
    let admin = c.required(p, o, "admin").and_then(|a| c.boolean(&p.key("admin"), a));
    let mut steps = Vec::new();
    if let Some(list) = c.required(p, o, "steps") {
        let sp = p.key("steps");
        if let Some(items) = c.array(&sp, list, Some(MAX_INSTRUCTION_STEPS)) {
            if items.is_empty() {
                c.push(&sp, IssueKind::Length, "must have at least 1 step");
            }
            for (i, item) in items.iter().enumerate() {
                let ip = sp.index(i);
                let Some(so) = c.object(&ip, item) else { continue };
                c.unknown_fields(&ip, so, &["text", "command", "url", "sha256"]);
                let text = c.req_text(&ip, so, "text", 1, MAX_STEP_TEXT_CHARS);
                let command = so.get("command").and_then(|v| {
                    let cp = ip.key("command");
                    let s = c.string(&cp, v)?;
                    if s.is_empty() || s.len() > MAX_STEP_COMMAND_BYTES {
                        c.push(&cp, IssueKind::Length, format!("must be 1 to {MAX_STEP_COMMAND_BYTES} bytes"));
                        None
                    } else if !rules::is_printable_ascii(s) {
                        c.push(&cp, IssueKind::Pattern, "must be printable ASCII (0x20 to 0x7E)");
                        None
                    } else if admin_reason(s).is_err() {
                        c.push(&cp, IssueKind::Pattern, "has an unclosed quote or a trailing backslash");
                        None
                    } else {
                        Some(s.to_owned())
                    }
                });
                let url = so.get("url").and_then(|v| {
                    let up = ip.key("url");
                    let s = c.string(&up, v)?;
                    if s.len() > rules::MAX_URL_LEN {
                        c.push(&up, IssueKind::Length, format!("at most {} characters", rules::MAX_URL_LEN));
                        None
                    } else if !rules::is_https_url(s) {
                        c.push(&up, IssueKind::Pattern, "must be an https:// URL of printable ASCII (IDNs as punycode)");
                        None
                    } else {
                        Some(s.to_owned())
                    }
                });
                let sha256 = so.get("sha256").and_then(|v| {
                    let hp = ip.key("sha256");
                    let s = c.string(&hp, v)?;
                    if !rules::is_lower_hex(s, 64) {
                        c.push(&hp, IssueKind::Pattern, "must be 64 lowercase hex characters");
                        None
                    } else if !so.contains_key("url") {
                        c.push(&hp, IssueKind::Dependency, "`sha256` needs `url`");
                        None
                    } else {
                        Some(s.to_owned())
                    }
                });
                if let Some(text) = text {
                    steps.push(InstructionStep { text, command, url, sha256 });
                }
            }
        }
    }
    if admin == Some(false) {
        for (i, s) in steps.iter().enumerate() {
            if let Some(Ok(Some(why))) = s.command.as_deref().map(admin_reason) {
                c.push(&p.key("admin"), IssueKind::Dependency, format!("admin must be true: step {i}'s command needs it ({why})"));
                break;
            }
        }
    }
    if c.issues.len() != before {
        return None;
    }
    Some(Instruction { id: id?, title: title?, admin: admin?, steps })
}

/// Validate a `settings` array on its own, by the rules of the manifest's `settings` (§3.2): at
/// most [`super::MAX_SETTINGS`] definitions, each valid, keys unique. Paths are relative to the
/// array (`/0/key`). `plugins.list` carries the installed manifest's array (§8.2).
pub fn parse_settings(v: &Value) -> Result<Vec<SettingDef>, ManifestError> {
    let mut c = Ctx::default();
    let root = FieldPath::root();
    let mut out = Vec::new();
    if let Some(items) = c.array(&root, v, Some(MAX_SETTINGS)) {
        let mut keys = HashSet::new();
        for (i, item) in items.iter().enumerate() {
            if let Some(def) = parse_setting(&mut c, &root.index(i), item, &mut keys) {
                out.push(def);
            }
        }
    }
    if c.issues.is_empty() {
        Ok(out)
    } else {
        Err(ManifestError { issues: c.issues })
    }
}

fn parse_setting(c: &mut Ctx, p: &FieldPath, v: &Value, keys: &mut HashSet<String>) -> Option<SettingDef> {
    let obj = c.object(p, v)?;
    let ty = c.required(p, obj, "type").and_then(|t| c.string(&p.key("type"), t))?;
    let extra: &[&str] = match ty {
        "toggle" | "text" => &[],
        "slider" => &["min", "max", "step"],
        "select" => &["options"],
        other => {
            c.push(&p.key("type"), IssueKind::Enum, format!("unknown setting type `{other}` (expected toggle, slider, select or text)"));
            return None;
        }
    };
    let mut allowed = vec!["type", "key", "label", "default"];
    allowed.extend_from_slice(extra);
    c.unknown_fields(p, obj, &allowed);
    let before = c.issues.len();

    let key = c.required(p, obj, "key").and_then(|k| {
        let kp = p.key("key");
        let s = c.string(&kp, k)?;
        if !rules::is_setting_key(s) {
            c.push(&kp, IssueKind::Pattern, "must match ^[a-zA-Z][a-zA-Z0-9_]{0,31}$");
            None
        } else if !keys.insert(s.to_owned()) {
            c.push(&kp, IssueKind::Duplicate, format!("setting key `{s}` is used twice"));
            None
        } else {
            Some(s.to_owned())
        }
    });
    let label = c.req_text(p, obj, "label", 1, MAX_TITLE_CHARS);
    let default = c.required(p, obj, "default");
    let dp = p.key("default");

    let def = match ty {
        "toggle" => {
            let d = default.and_then(|d| c.boolean(&dp, d));
            SettingDef::Toggle { key: key?, label: label?, default: d? }
        }
        "text" => {
            let d = default.and_then(|d| c.text(&dp, d, 0, MAX_TEXT_SETTING_CHARS));
            SettingDef::Text { key: key?, label: label?, default: d? }
        }
        "slider" => {
            let min = c.required(p, obj, "min").and_then(|v| c.number(&p.key("min"), v));
            let max = c.required(p, obj, "max").and_then(|v| c.number(&p.key("max"), v));
            let step = c.required(p, obj, "step").and_then(|v| c.number(&p.key("step"), v));
            let d = default.and_then(|v| c.number(&dp, v));
            if let Some(s) = step {
                if s <= 0.0 {
                    c.push(&p.key("step"), IssueKind::Range, "must be greater than 0");
                }
            }
            if let (Some(lo), Some(hi)) = (min, max) {
                if lo >= hi {
                    c.push(&p.key("max"), IssueKind::Range, format!("must be greater than min ({lo})"));
                } else if let Some(d) = d {
                    if d < lo || d > hi {
                        c.push(&dp, IssueKind::Range, format!("must be within [min, max] = [{lo}, {hi}]"));
                    }
                }
            }
            SettingDef::Slider { key: key?, label: label?, min: min?, max: max?, step: step?, default: d? }
        }
        _ => {
            // select
            let op = p.key("options");
            let mut options = Vec::new();
            let mut options_ok = false;
            if let Some(items) = c.required(p, obj, "options").and_then(|v| c.array(&op, v, Some(MAX_SELECT_OPTIONS))) {
                options_ok = !items.is_empty() && items.len() <= MAX_SELECT_OPTIONS;
                if items.is_empty() {
                    c.push(&op, IssueKind::Length, "must have at least 1 option");
                }
                let mut seen = HashSet::new();
                for (i, item) in items.iter().enumerate() {
                    let ip = op.index(i);
                    let Some(o) = c.object(&ip, item) else {
                        options_ok = false;
                        continue;
                    };
                    c.unknown_fields(&ip, o, &["value", "label"]);
                    let value = c.req_text(&ip, o, "value", 1, MAX_TITLE_CHARS);
                    let olabel = c.req_text(&ip, o, "label", 1, MAX_TITLE_CHARS);
                    match (value, olabel) {
                        (Some(value), Some(label)) => {
                            if !seen.insert(value.clone()) {
                                c.push(&ip.key("value"), IssueKind::Duplicate, format!("option value `{value}` is used twice"));
                                options_ok = false;
                            }
                            options.push(SelectOption { value, label });
                        }
                        _ => options_ok = false,
                    }
                }
            }
            let d = default.and_then(|v| c.string(&dp, v).map(str::to_owned));
            if let Some(d) = &d {
                if options_ok && !options.iter().any(|o| &o.value == d) {
                    c.push(&dp, IssueKind::Enum, format!("`{d}` is not one of the option values"));
                }
            }
            SettingDef::Select { key: key?, label: label?, options, default: d? }
        }
    };
    (c.issues.len() == before).then_some(def)
}

#[cfg(test)]
mod scoped_tests {
    use super::*;

    #[test]
    fn home_read_rules() {
        for ok in [
            ".config/environment.d/50-xess-xmx.conf",
            ".cache/xess-xmx/driver-status",
            ".local/share/applications/x.desktop",
            ".config/MangoHud/MangoHud.conf",
            ".config/monkey.conf",
        ] {
            assert_eq!(check_home_read_path(ok), Ok(()), "{ok}");
        }
        for (bad, kind) in [
            (".ssh/id_rsa", IssueKind::Pattern),
            (".steam/steam/config", IssueKind::Pattern),
            (".config", IssueKind::Pattern),
            (".config/", IssueKind::Pattern),
            (".config/*.conf", IssueKind::Pattern),
            (".config/../.ssh/x", IssueKind::Pattern),
            (".config/.hidden", IssueKind::Pattern),
            (".local/share/Steam/config/loginusers.vdf", IssueKind::Forbidden),
            (".local/share/steam", IssueKind::Forbidden),
            (".config/chromium/Default/x", IssueKind::Forbidden),
            (".config/GH/hosts.yml", IssueKind::Forbidden),
            (".config/x/token.txt", IssueKind::Forbidden),
            (".config/x/API_KEY", IssueKind::Forbidden),
            (".config/x/keys", IssueKind::Forbidden),
            (".config/x/key2", IssueKind::Forbidden),
            (".config/x/server.pem", IssueKind::Forbidden),
            (".config/x/id_ed25519", IssueKind::Forbidden),
            (".config/oauth/x", IssueKind::Forbidden),
            (".config/x/sessions.json", IssueKind::Forbidden),
        ] {
            assert_eq!(check_home_read_path(bad).map_err(|e| e.0), Err(kind), "{bad}");
        }
        // Whole segments: `.config/ghostty` is not below `.config/gh`; `keyboard` has no `key` word.
        assert_eq!(check_home_read_path(".config/ghostty/config"), Ok(()));
        assert_eq!(check_home_read_path(".config/x/keyboard.conf"), Ok(()));
        assert_eq!(check_home_read_path(".config/monkeys/x"), Ok(()));
        // Other apps' secrets and history, and suffixed variants of every listed segment.
        for bad in [
            ".config/syncthing/config.xml",
            ".config/gcloud/configurations/config_default",
            ".config/Nextcloud/nextcloud.cfg",
            ".config/Slack/storage",
            ".config/Signal/config.json",
            ".config/Element/x",
            ".local/share/heroic/store",
            ".local/share/fish/fish_history",
            ".config/fish/fish_history",
            ".local/share/recently-used.xbel",
            ".local/share/recently-used.xbel.bak",
            ".config/google-chrome-beta/Default/x",
            ".config/google-chrome-unstable",
            ".config/chromium.bak/x",
            ".config/Code_old/x",
            ".config/discord_canary/x",
            ".config/signal/x",
        ] {
            assert_eq!(check_home_read_path(bad).map_err(|e| e.0), Err(IssueKind::Forbidden), "{bad}");
        }
        // A suffix needs one of `-`, `_`, `.`, `~` right after the listed segment.
        for ok in
            [".config/chromiumos/x", ".config/Codex/x", ".config/signalwatch/x", ".local/share/fish/functions/x.fish", ".config/heroics"]
        {
            assert_eq!(check_home_read_path(ok), Ok(()), "{ok}");
        }
    }

    #[test]
    fn system_read_rules() {
        for ok in [
            "/proc/cmdline",
            "/var/lib/oxp3-tool/state.json",
            "/run/oxp3-tool-boot-entries-unfinished",
            "/etc/oxp3-hw/limits.toml",
            "/usr/share/steamos-manager/remotes.d/50-oxp3-hw.toml",
            "/etc/os-release",
            "/run/mediad",
            "/etc/machine-info",
        ] {
            assert_eq!(check_system_read_path(ok), Ok(()), "{ok}");
        }
        for bad in [
            "/etc/machine-id",
            "/var/lib/dbus/machine-id",
            "/var/lib/AccountsService/users/deck",
            "/run/NetworkManager/x",
            "/run/media/deck/SD",
            "/etc/shadow-",
            "/etc/gshadow-",
            "/etc/sudoers.d/x",
            "/etc/sudoers.bak",
            "/etc/ssh_config",
            "/var/lib/dbus/machine-id.old",
            "/etc/wireguard_old/x",
        ] {
            assert_eq!(check_system_read_path(bad).map_err(|e| e.0), Err(IssueKind::Forbidden), "{bad}");
        }
        // systemRead compares exactly (case-sensitive paths); `~` never passes the segment pattern.
        assert_eq!(check_system_read_path("/etc/Machine-ID"), Ok(()));
        assert!(check_system_read_path("/etc/shadow~").is_err() && check_home_read_path(".config/gh~/x").is_err());
    }

    #[test]
    fn home_read_denylist_matches_spec() {
        let spec = include_str!("../../../../docs/spec/SPEC.md");
        let start = spec.find("Refused at or below").unwrap();
        let text = &spec[start..start + spec[start..].find("Also refused").unwrap()];
        let spans: Vec<&str> = text.split('`').skip(1).step_by(2).collect();
        assert_eq!(spans, HOME_READ_DENYLIST);
    }

    /// The backticked spans of SPEC §3.2 between `from` and the next `to` after it.
    fn spec_spans(from: &str, to: &str) -> Vec<String> {
        let spec = include_str!("../../../../docs/spec/SPEC.md");
        let spec = spec.split_whitespace().collect::<Vec<_>>().join(" ");
        let start = spec.find(from).unwrap_or_else(|| panic!("{from}")) + from.len();
        let text = &spec[start..start + spec[start..].find(to).unwrap_or_else(|| panic!("{to}"))];
        text.split('`').skip(1).step_by(2).map(str::to_owned).collect()
    }

    #[test]
    fn env_and_system_read_lists_match_spec() {
        assert_eq!(spec_spans("unique names `^[A-Z_][A-Z0-9_]{0,63}$`; none containing", "; none with"), ENV_SECRET_SUBSTRINGS);
        assert_eq!(spec_spans("none with a `_`-separated part equal to", "; none ending in"), ENV_SECRET_PARTS);
        assert_eq!(spec_spans("`_URL` or `_URI`; and none of", "(lowercase proxy"), ENV_DENIED_NAMES);
        assert_eq!(spec_spans("Never allowed at or below (whole segments", "; also refused"), SYSTEM_READ_DENYLIST);
        let prefixes = spec_spans("each `/proc/cmdline` or one of", "followed by");
        assert_eq!(prefixes, SYSTEM_READ_PREFIXES);
    }

    #[test]
    fn env_read_rules() {
        for ok in ["VK_DRIVER_FILES", "XDG_CURRENT_DESKTOP", "MESA_LOADER_DRIVER_OVERRIDE", "LANG", "_X"] {
            assert_eq!(check_env_read_name(ok), Ok(()), "{ok}");
        }
        for (bad, kind) in [
            ("lang", IssueKind::Pattern),
            ("1X", IssueKind::Pattern),
            ("GITHUB_TOKEN", IssueKind::Forbidden),
            ("XDG_SESSION_ID", IssueKind::Forbidden),
            ("DBUS_SESSION_BUS_ADDRESS", IssueKind::Forbidden),
            ("AWS_KEY", IssueKind::Forbidden),
            ("SENTRY_DSN", IssueKind::Forbidden),
            ("HTTPS_PROXY", IssueKind::Forbidden),
            ("DATABASE_URL", IssueKind::Forbidden),
            ("SSH_AUTH_SOCK", IssueKind::Forbidden),
            ("PWD", IssueKind::Forbidden),
            ("OLDPWD", IssueKind::Forbidden),
            ("KRB5CCNAME", IssueKind::Forbidden),
            ("XAUTHORITY", IssueKind::Forbidden),
        ] {
            assert_eq!(check_env_read_name(bad).map_err(|e| e.0), Err(kind), "{bad}");
        }
        assert!(check_env_read_name(&"A".repeat(64)).is_ok());
        assert!(check_env_read_name(&"A".repeat(65)).is_err());
    }

    #[test]
    fn user_units() {
        for ok in ["xess-xmx-check.service", "foo@bar.timer", "a:b_c.d-e.socket", "x.mount"] {
            assert!(check_user_unit(ok).is_ok(), "{ok}");
        }
        for bad in ["x", ".service", "x.slice", "a b.service", "x/y.service"] {
            assert!(check_user_unit(bad).is_err(), "{bad}");
        }
    }
}
