// SPDX-License-Identifier: MIT
//! `manifest.json` (`manifestVersion` 1, with the v1.1 and Phase D fields, §3.2): types, validation
//! and helpers.
//!
//! [`Manifest::parse`] is the only way to get a [`Manifest`] from untrusted JSON: it runs every rule
//! of §3.2 and reports *all* violations with their field path (see [`ManifestError`]). The
//! `Deserialize` impl of [`Manifest`] goes through the same validation, so a `Manifest` value
//! embedded in another message (e.g. the runtime `init` message) is always valid too.
//!
//! Two rules depend on host data: launch-variable names must be keys of the host's
//! `launch-vars.json`, and media groups must be known. [`Manifest::parse`] checks them against the
//! v1.1 built-in lists; hostd passes its compiled-in files with [`Manifest::parse_with`].
//!
//! The rules are mirrored in `schemas/manifest.schema.json`; rules JSON Schema cannot express are
//! listed in that schema's `description` and are marked in the fixture expectations.

mod allowlists;
mod instructions;
mod parse;
mod permission;

use std::borrow::Borrow;
use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::layers::{Layer, LayerSet, Robustness};

pub use allowlists::{
    compile_values, is_denied_launch_var, is_env_name, is_launch_value, AllowlistError, LaunchVarAllowlist, LaunchVarEntry, MediaGroups,
    ValuesPatternError, DENIED_VAR_NAMES, DENIED_VAR_PREFIXES, LAUNCH_VARS_SCHEMA, MAX_LAUNCH_VALUE_BYTES, MAX_VALUES_PATTERN_CHARS,
    MEDIA_GROUPS_SCHEMA, STEAM_MEDIA, V1_1_LAUNCH_VARS, VALUES_REGEX_SIZE_LIMIT,
};
pub use instructions::{
    admin_reason, runs_code, tokenize as shell_tokenize, Token as ShellToken, Unparseable, Wrapper, ADMIN_WORDS, COMMAND_STRING_PROGRAMS,
    FLATPAK_SYSTEM_SUBCOMMANDS, MACHINECTL_SHELLS, MAX_COMMAND_NESTING, PIPE_SHELLS, RESERVED_COMMAND_PREFIXES, SYSTEM_BUS_OPTIONS,
    SYSTEM_BUS_PROGRAMS, USER_FLAG_PROGRAMS, WRAPPERS,
};
pub use parse::{
    check_env_read_name, check_home_read_path, check_system_read_path, check_user_unit, parse_settings, FieldPath, Issue, IssueKind,
    ManifestError, PathSeg, DENYLIST_SUFFIX_CHARS, HOME_READ_DENIED_NAMES, HOME_READ_DENYLIST, HOME_READ_PREFIXES, MAX_MANIFEST_BYTES,
    SYSTEM_READ_DENYLIST, SYSTEM_READ_PREFIXES,
};
pub use permission::{Permission, UnknownPermission, NOT_IN_V1_1};

/// The only supported `manifestVersion`.
pub const MANIFEST_VERSION: u32 = 1;
/// Maximum length of a plugin id.
pub const MAX_PLUGIN_ID_LEN: usize = crate::rules::MAX_PLUGIN_ID_LEN;
/// Maximum `name` length in characters.
pub const MAX_NAME_CHARS: usize = 64;
/// Maximum `description` length in characters.
pub const MAX_DESCRIPTION_CHARS: usize = 300;
/// Maximum number of contributions of one kind (`instructions`: [`MAX_INSTRUCTIONS`]).
pub const MAX_CONTRIBUTIONS_PER_KIND: usize = 8;
/// Maximum number of `contributes.instructions`.
pub const MAX_INSTRUCTIONS: usize = 24;
/// Maximum number of steps of one instruction.
pub const MAX_INSTRUCTION_STEPS: usize = 12;
/// Maximum instruction step `text` length in characters.
pub const MAX_STEP_TEXT_CHARS: usize = 500;
/// Maximum instruction step `command` length in bytes.
pub const MAX_STEP_COMMAND_BYTES: usize = 1024;
/// Maximum number of `network` entries, and of `network` entries plus distinct non-group `media`
/// hosts.
pub const MAX_NETWORK_HOSTS: usize = 16;
/// Maximum length of a `network` `reason` in characters.
pub const MAX_REASON_CHARS: usize = 120;
/// Maximum entries of `media.images` and of `media.video`.
pub const MAX_MEDIA_ENTRIES: usize = 16;
/// Maximum number of manifest `events`.
pub const MAX_EVENTS: usize = 16;
/// Maximum number of `launchOptions.vars`.
pub const MAX_LAUNCH_VARS: usize = 16;
/// Maximum number of `launchOptions.args`.
pub const MAX_LAUNCH_ARGS: usize = 8;
/// Maximum number of `homeRead` paths.
pub const MAX_HOME_READ: usize = 8;
/// Maximum number of `systemRead` paths (Phase H).
pub const MAX_SYSTEM_READ: usize = 8;
/// Maximum number of `envRead` names.
pub const MAX_ENV_READ: usize = 16;
/// Maximum number of `userUnits`.
pub const MAX_USER_UNITS: usize = 16;
/// Maximum number of `settings`.
pub const MAX_SETTINGS: usize = 32;
/// Maximum number of `programs` (Phase D).
pub const MAX_PROGRAMS: usize = 16;
/// Maximum number of `actions` (Phase D).
pub const MAX_ACTIONS: usize = 16;
/// Maximum number of `steamWrites` (Phase D).
pub const MAX_STEAM_WRITES: usize = 32;
/// Maximum length of titles and labels (contributions, settings, select options).
pub const MAX_TITLE_CHARS: usize = 64;
/// Maximum number of `authors`.
pub const MAX_AUTHORS: usize = 16;
/// Maximum number of `categories`.
pub const MAX_CATEGORIES: usize = 8;
/// Maximum number of options of a `select` setting.
pub const MAX_SELECT_OPTIONS: usize = 64;
/// Maximum length of a `text` setting value (characters; ≤ 4 KiB of UTF-8 so it fits a UI string).
pub const MAX_TEXT_SETTING_CHARS: usize = 1024;
/// Default `main` entry point.
pub const DEFAULT_MAIN: &str = "main.js";

// ---------------------------------------------------------------------------------------------
// Plugin id
// ---------------------------------------------------------------------------------------------

/// A validated plugin id: reverse-DNS, `^[a-z0-9]+(\.[a-z0-9-]+){2,}$`, at most 128 characters.
///
/// Plugin ids end up in file system paths ([`crate::paths`]) and URLs, so every constructor
/// validates; deserializing an invalid id fails.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PluginId(String);

/// Error returned for a string that is not a valid [`PluginId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "invalid plugin id `{0}`: must be reverse-DNS like `io.github.alice.notes` (^[a-z0-9]+(\\.[a-z0-9-]+){{2,}}$, at most 128 characters)"
)]
pub struct InvalidPluginId(pub String);

impl PluginId {
    /// Validate and wrap a plugin id.
    pub fn new(id: impl Into<String>) -> Result<Self, InvalidPluginId> {
        let id = id.into();
        if crate::rules::is_plugin_id(&id) {
            Ok(PluginId(id))
        } else {
            Err(InvalidPluginId(id))
        }
    }

    /// The id as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The id as an owned string.
    pub fn into_string(self) -> String {
        self.0
    }
}

/// Is `s` a valid plugin id?
pub fn is_valid_plugin_id(s: &str) -> bool {
    crate::rules::is_plugin_id(s)
}

impl fmt::Display for PluginId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for PluginId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for PluginId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl FromStr for PluginId {
    type Err = InvalidPluginId;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        PluginId::new(s)
    }
}

impl TryFrom<String> for PluginId {
    type Error = InvalidPluginId;
    fn try_from(s: String) -> Result<Self, Self::Error> {
        PluginId::new(s)
    }
}

impl TryFrom<&str> for PluginId {
    type Error = InvalidPluginId;
    fn try_from(s: &str) -> Result<Self, Self::Error> {
        PluginId::new(s)
    }
}

impl PartialEq<str> for PluginId {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for PluginId {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl Serialize for PluginId {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for PluginId {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        PluginId::new(s).map_err(serde::de::Error::custom)
    }
}

// ---------------------------------------------------------------------------------------------
// Manifest
// ---------------------------------------------------------------------------------------------

/// `tier` is reserved (§3.2): absent or `"sandboxed"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// The only tier in v1: logic runs in the host sandbox.
    Sandboxed,
}

/// A validated `manifest.json`.
///
/// Construct with [`Manifest::parse`] / [`Manifest::from_value`] (or deserialize, which validates).
/// Serializing writes the canonical form: optional empty lists and absent options are omitted,
/// `main` is always written, `network` entries without `reason`/`when` are written as strings.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    /// Always [`MANIFEST_VERSION`].
    pub manifest_version: u32,
    /// Reverse-DNS plugin id.
    pub id: PluginId,
    /// Display name, 1–64 characters.
    pub name: String,
    /// Plugin version (semver 2.0).
    pub version: semver::Version,
    /// One-line description, 1–300 characters.
    pub description: String,
    /// Author names (optional; at most 16).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub authors: Vec<String>,
    /// SPDX license expression (optional).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// `https` URL of the source repository (optional).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Range of host API versions the plugin works with; always satisfied by
    /// [`crate::HOST_API_VERSION`] once validated.
    pub api: semver::VersionReq,
    /// Entry module, package-relative (default [`DEFAULT_MAIN`]).
    pub main: String,
    /// Package-relative icon under `assets/` (optional).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Store categories (optional).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<String>,
    /// What the plugin adds to which surface.
    #[serde(skip_serializing_if = "Contributes::is_empty")]
    pub contributes: Contributes,
    /// Requested permissions, unique.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<Permission>,
    /// Hosts `net.fetch` may reach.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<NetworkHost>,
    /// Remote media sources the renderers may show (§6.4).
    #[serde(skip_serializing_if = "Media::is_empty")]
    pub media: Media,
    /// Events that start a stopped sandbox (§5.2).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<String>,
    /// Launch-option variables and arguments the plugin manages (`steam.apps.launchOptions`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub launch_options: Option<LaunchOptionsDecl>,
    /// Paths under `$HOME` `fs.home.read` may read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub home_read: Vec<String>,
    /// Environment variables `session.env.read` may read.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub env_read: Vec<String>,
    /// User units `systemd.user.units` reports.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub user_units: Vec<String>,
    /// Absolute system paths `fs.system.read` may read (Phase H).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub system_read: Vec<String>,
    /// The Python backend's entry file (Phase D, §5.5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// Programs the backend may run in its sandbox (Phase D): `/usr/bin/…` or `bin/…`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub programs: Vec<String>,
    /// Root actions (Phase D, §12).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ActionDecl>,
    /// The plugin-callable writes the plugin calls (Phase D, §7.2).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steam_writes: Vec<SteamWrite>,
    /// The Decky plugin this package is a fork of (Phase D, §9.3).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<Upstream>,
    /// How it is drawn inside Steam, as written ([`Manifest::look`] applies the default; Phase D, §6.8).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub look: Option<Look>,
    /// User-facing settings.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<SettingDef>,
    /// Reserved; absent or [`Tier::Sandboxed`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tier: Option<Tier>,
}

impl<'de> Deserialize<'de> for Manifest {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        Manifest::from_value(&v).map_err(serde::de::Error::custom)
    }
}

/// The host lists a manifest is checked against.
#[derive(Debug, Clone, Copy)]
pub struct Validation<'a> {
    /// The launch-variable allowlist (`launch-vars.json`).
    pub launch_vars: &'a LaunchVarAllowlist,
    /// The media groups (`media-groups.json`).
    pub media_groups: &'a MediaGroups,
}

impl Validation<'static> {
    /// The v1.1 built-in lists.
    pub fn builtin() -> Validation<'static> {
        use std::sync::OnceLock;
        static VARS: OnceLock<LaunchVarAllowlist> = OnceLock::new();
        static GROUPS: OnceLock<MediaGroups> = OnceLock::new();
        Validation { launch_vars: VARS.get_or_init(LaunchVarAllowlist::builtin), media_groups: GROUPS.get_or_init(MediaGroups::builtin) }
    }
}

impl Manifest {
    /// Parse and validate `manifest.json` text against the built-in host lists. Returns every
    /// violation found.
    pub fn parse(json: &str) -> Result<Manifest, ManifestError> {
        parse::parse_str(json, &Validation::builtin())
    }

    /// Parse and validate against the given host lists (hostd: its compiled-in files).
    pub fn parse_with(json: &str, rules: &Validation<'_>) -> Result<Manifest, ManifestError> {
        parse::parse_str(json, rules)
    }

    /// Validate an already-parsed JSON value.
    pub fn from_value(v: &Value) -> Result<Manifest, ManifestError> {
        parse::parse_value(v, &Validation::builtin())
    }

    /// Validate an already-parsed JSON value against the given host lists.
    pub fn from_value_with(v: &Value, rules: &Validation<'_>) -> Result<Manifest, ManifestError> {
        parse::parse_value(v, rules)
    }

    /// Re-validate this manifest (e.g. one built or edited in code) against every §3.2 rule.
    pub fn validate(&self) -> Result<(), ManifestError> {
        let v = serde_json::to_value(self).map_err(|e| ManifestError::internal(e.to_string()))?;
        parse::parse_value(&v, &Validation::builtin()).map(|_| ())
    }

    /// Layers this manifest declares (§3.3): the base layer of each requested permission
    /// ([`Permission::layer`]) ∪ the layers its contributions imply (`panels`, `commands`,
    /// `settings`, `instructions` → L1; `looks` → L0; `quickAccessTabs`, `gamePageSections`,
    /// `storePageSections`, `libraryContextMenu`, `routes` → L3), plus L2 when `events` lists `gamePage.opened` and
    /// whenever L3 is declared (shim-l3 needs the shim).
    ///
    /// hostd refuses any call or contribution whose layer is not in this set.
    pub fn declared_layers(&self) -> LayerSet {
        let mut set = LayerSet::EMPTY;
        for kind in ContributionKind::ALL {
            if self.contributes.count(kind) > 0 {
                set.insert(kind.layer());
            }
        }
        if !self.settings.is_empty() {
            set.insert(Layer::L1);
        }
        for p in &self.permissions {
            set.insert(p.layer());
        }
        if self.events.iter().any(|e| e == "gamePage.opened") || set.contains(Layer::L3) {
            set.insert(Layer::L2);
        }
        set
    }

    /// Does the plugin make network requests? True when `network` lists hosts (validation
    /// guarantees the `network` permission is then requested too).
    pub fn requires_network(&self) -> bool {
        !self.network.is_empty()
    }

    /// The `network` hosts.
    pub fn network_hosts(&self) -> impl Iterator<Item = &str> {
        self.network.iter().map(|n| n.host.as_str())
    }

    /// Every server the plugin can contact, as the consent prompt lists them under "Can contact
    /// these servers": the `network` hosts, then the distinct non-group `media` hosts that are
    /// not already listed.
    pub fn contacted_hosts(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.network_hosts().collect();
        for h in self.media.hosts() {
            if !out.contains(&h) {
                out.push(h);
            }
        }
        out
    }

    /// Does the manifest request `p`?
    pub fn has_permission(&self, p: Permission) -> bool {
        self.permissions.contains(&p)
    }

    /// Robustness label for the store (§3.4).
    pub fn robustness(&self) -> Robustness {
        crate::layers::robustness(self)
    }

    /// The surfaces (panels, game-page sections, quick access tabs, routes) the plugin can render.
    pub fn surfaces(&self) -> Vec<SurfaceDecl<'_>> {
        let c = &self.contributes;
        let mut out = Vec::new();
        out.extend(c.panels.iter().map(|p| SurfaceDecl { kind: SurfaceKind::Panel, id: &p.id, title: &p.title, icon: p.icon.as_deref() }));
        out.extend(c.game_page_sections.iter().map(|p| SurfaceDecl {
            kind: SurfaceKind::GamePageSection,
            id: &p.id,
            title: &p.title,
            icon: None,
        }));
        out.extend(c.store_page_sections.iter().map(|p| SurfaceDecl {
            kind: SurfaceKind::StorePageSection,
            id: &p.id,
            title: &p.title,
            icon: None,
        }));
        out.extend(c.quick_access_tabs.iter().map(|p| SurfaceDecl {
            kind: SurfaceKind::QuickAccessTab,
            id: &p.id,
            title: &p.title,
            icon: p.icon.as_deref(),
        }));
        out.extend(c.routes.iter().map(|r| SurfaceDecl { kind: SurfaceKind::Route, id: &r.id, title: &r.title, icon: None }));
        out
    }

    /// Its `look` (§3.2): as written, else `elements` for a Decky fork (`upstream`) and `bathysphere` otherwise.
    pub fn look(&self) -> Look {
        self.look.unwrap_or(if self.upstream.is_some() { Look::Elements } else { Look::Bathysphere })
    }

    /// Does the manifest declare surface `kind`/`id`?
    pub fn has_surface(&self, kind: SurfaceKind, id: &str) -> bool {
        self.contributes.ids(kind.contribution_kind()).any(|x| x == id)
    }

    /// Find a setting definition by key.
    pub fn setting(&self, key: &str) -> Option<&SettingDef> {
        self.settings.iter().find(|s| s.key() == key)
    }

    /// Is toggle `key` on: `true` in `settings`, or, when `settings` does not hold `key`, `true`
    /// as the setting's default? A caller that passes only the stored values gets the same answer
    /// as one that fills the defaults in (`when` gates: [`image_host_allowed`],
    /// [`crate::rpc::broker::check_fetch_target`]).
    pub fn toggle_on(&self, settings: &Map<String, Value>, key: &str) -> bool {
        match settings.get(key) {
            Some(v) => *v == Value::Bool(true),
            None => self.setting(key).is_some_and(|d| d.default_value() == Value::Bool(true)),
        }
    }

    /// Is `key` a `toggle` setting that gates a `network` host (`when`, §3.2)? Such settings are
    /// drawn on L3 as "Change this in Bathysphere Home" and shim-l3 may not change them (§6.2).
    pub fn is_when_toggle(&self, key: &str) -> bool {
        self.network.iter().any(|n| n.when.as_deref() == Some(key))
    }

    /// Find an instruction by id.
    pub fn instruction(&self, id: &str) -> Option<&Instruction> {
        self.contributes.instructions.iter().find(|i| i.id == id)
    }

    /// The `settings` object a freshly installed plugin starts with: every key at its default.
    pub fn default_settings(&self) -> Map<String, Value> {
        self.settings.iter().map(|s| (s.key().to_owned(), s.default_value())).collect()
    }

    /// What a UI tree of this plugin may reference (§6.2 `instructions` and `setting` nodes).
    pub fn tree_context(&self) -> crate::ui::PluginContext {
        crate::ui::PluginContext {
            instructions: self.contributes.instructions.iter().map(|i| (i.id.clone(), i.steps.len())).collect(),
            settings: self.settings.iter().map(|s| s.key().to_owned()).collect(),
        }
    }

    /// Package-relative paths the manifest references (`main`, icons, look `lut`, `backend`, `bin/`
    /// programs) with the field they come from. §3.2: they must exist in the package (checked at
    /// pack/install with [`Manifest::check_package_paths`]).
    pub fn package_paths(&self) -> Vec<(FieldPath, &str)> {
        let mut out = vec![(FieldPath::root().key("main"), self.main.as_str())];
        if let Some(icon) = &self.icon {
            out.push((FieldPath::root().key("icon"), icon));
        }
        let c = FieldPath::root().key("contributes");
        for (i, p) in self.contributes.panels.iter().enumerate() {
            if let Some(icon) = &p.icon {
                out.push((c.key("panels").index(i).key("icon"), icon));
            }
        }
        for (i, p) in self.contributes.quick_access_tabs.iter().enumerate() {
            if let Some(icon) = &p.icon {
                out.push((c.key("quickAccessTabs").index(i).key("icon"), icon));
            }
        }
        for (i, l) in self.contributes.looks.iter().enumerate() {
            out.push((c.key("looks").index(i).key("lut"), &l.lut));
        }
        if let Some(b) = &self.backend {
            out.push((FieldPath::root().key("backend"), b));
        }
        for (i, p) in self.programs.iter().enumerate().filter(|(_, p)| !p.starts_with('/')) {
            out.push((FieldPath::root().key("programs").index(i), p));
        }
        out
    }

    /// Check that every [`package_paths`](Manifest::package_paths) entry exists, using `exists`
    /// (called with the package-relative path) to look into the package.
    pub fn check_package_paths(&self, mut exists: impl FnMut(&str) -> bool) -> Result<(), ManifestError> {
        let issues: Vec<Issue> = self
            .package_paths()
            .into_iter()
            .filter(|(_, p)| !exists(p))
            .map(|(path, p)| Issue { path, kind: IssueKind::Missing, message: format!("`{p}` does not exist in the package") })
            .collect();
        if issues.is_empty() {
            Ok(())
        } else {
            Err(ManifestError { issues })
        }
    }

    /// What changed in the consent fields from `granted` (the version whose consent the user gave)
    /// to `self` (§3.2, §4): added permissions and changed consent fields. Removed permissions
    /// need no consent.
    pub fn consent_change(&self, granted: &Manifest) -> ConsentChange {
        let added_permissions = self.permissions.iter().copied().filter(|p| !granted.permissions.contains(p)).collect::<Vec<_>>();
        let mut changed = Vec::new();
        let c = &self.contributes;
        let g = &granted.contributes;
        let checks: [(ConsentField, bool); 15] = [
            (ConsentField::Network, self.network != granted.network),
            (ConsentField::Media, self.media != granted.media),
            (ConsentField::Events, self.events != granted.events),
            (ConsentField::Background, c.background != g.background),
            (ConsentField::LaunchOptions, self.launch_options != granted.launch_options),
            (ConsentField::HomeRead, self.home_read != granted.home_read),
            (ConsentField::EnvRead, self.env_read != granted.env_read),
            (ConsentField::UserUnits, self.user_units != granted.user_units),
            (ConsentField::SystemRead, self.system_read != granted.system_read),
            (ConsentField::Instructions, c.instructions != g.instructions),
            (ConsentField::Backend, self.backend != granted.backend),
            (ConsentField::Programs, self.programs != granted.programs),
            (ConsentField::Actions, self.actions != granted.actions),
            (ConsentField::SteamWrites, self.steam_writes != granted.steam_writes),
            (ConsentField::Routes, c.routes != g.routes),
        ];
        for (field, differs) in checks {
            if differs {
                changed.push(field);
            }
        }
        ConsentChange { added_permissions, changed }
    }
}

/// One surface a plugin declares, from [`Manifest::surfaces`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SurfaceDecl<'a> {
    /// Surface kind.
    pub kind: SurfaceKind,
    /// Contribution id.
    pub id: &'a str,
    /// Title.
    pub title: &'a str,
    /// Package-relative icon, if any.
    pub icon: Option<&'a str>,
}

// ---------------------------------------------------------------------------------------------
// Consent fields
// ---------------------------------------------------------------------------------------------

/// The consent fields besides permissions (§3.2): changing one needs new consent. Wire names are
/// those of `ConsentRequest.update.changed` (§8.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ConsentField {
    /// `network`
    Network,
    /// `media`
    Media,
    /// `events`
    Events,
    /// `contributes.background`
    Background,
    /// `launchOptions`
    LaunchOptions,
    /// `homeRead`
    HomeRead,
    /// `envRead`
    EnvRead,
    /// `userUnits`
    UserUnits,
    /// `systemRead` (Phase H)
    SystemRead,
    /// `contributes.instructions`
    Instructions,
    /// `backend` (Phase D)
    Backend,
    /// `programs` (Phase D)
    Programs,
    /// `actions` (Phase D)
    Actions,
    /// `steamWrites` (Phase D)
    SteamWrites,
    /// `contributes.routes` (Phase D)
    Routes,
}

impl ConsentField {
    /// All consent fields in §8.2 `changed` order.
    pub const ALL: [ConsentField; 15] = [
        ConsentField::Network,
        ConsentField::Media,
        ConsentField::Events,
        ConsentField::Background,
        ConsentField::LaunchOptions,
        ConsentField::HomeRead,
        ConsentField::EnvRead,
        ConsentField::UserUnits,
        ConsentField::SystemRead,
        ConsentField::Instructions,
        ConsentField::Backend,
        ConsentField::Programs,
        ConsentField::Actions,
        ConsentField::SteamWrites,
        ConsentField::Routes,
    ];

    /// Wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            ConsentField::Network => "network",
            ConsentField::Media => "media",
            ConsentField::Events => "events",
            ConsentField::Background => "background",
            ConsentField::LaunchOptions => "launchOptions",
            ConsentField::HomeRead => "homeRead",
            ConsentField::EnvRead => "envRead",
            ConsentField::UserUnits => "userUnits",
            ConsentField::SystemRead => "systemRead",
            ConsentField::Instructions => "instructions",
            ConsentField::Backend => "backend",
            ConsentField::Programs => "programs",
            ConsentField::Actions => "actions",
            ConsentField::SteamWrites => "steamWrites",
            ConsentField::Routes => "routes",
        }
    }
}

/// Result of [`Manifest::consent_change`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ConsentChange {
    /// Permissions the new manifest adds.
    pub added_permissions: Vec<Permission>,
    /// Consent fields that differ.
    pub changed: Vec<ConsentField>,
}

impl ConsentChange {
    /// Does the change need new consent (§4)?
    pub fn needs_consent(&self) -> bool {
        !self.added_permissions.is_empty() || !self.changed.is_empty()
    }
}

// ---------------------------------------------------------------------------------------------
// network, media, launchOptions
// ---------------------------------------------------------------------------------------------

/// One `network` entry: a hostname, or `{host, reason?, when?}`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct NetworkHost {
    /// Exact lowercase hostname.
    pub host: String,
    /// Why the plugin contacts it (1–120 chars), shown at consent.
    pub reason: Option<String>,
    /// Key of a `toggle` setting: `net.fetch` to the host is refused while it is false.
    pub when: Option<String>,
}

impl NetworkHost {
    /// A plain host entry.
    pub fn host(host: impl Into<String>) -> NetworkHost {
        NetworkHost { host: host.into(), reason: None, when: None }
    }
}

impl Serialize for NetworkHost {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.reason.is_none() && self.when.is_none() {
            return s.serialize_str(&self.host);
        }
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(None)?;
        m.serialize_entry("host", &self.host)?;
        if let Some(r) = &self.reason {
            m.serialize_entry("reason", r)?;
        }
        if let Some(w) = &self.when {
            m.serialize_entry("when", w)?;
        }
        m.end()
    }
}

/// A `media` entry: a hostname or a host-maintained group.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MediaSource {
    /// An exact hostname (needs permission `network`).
    Host(String),
    /// A group (`@steam-media`).
    Group(String),
}

impl MediaSource {
    /// The entry as written.
    pub fn as_str(&self) -> &str {
        match self {
            MediaSource::Host(h) | MediaSource::Group(h) => h,
        }
    }
}

impl Serialize for MediaSource {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.as_str())
    }
}

/// Is `s` a media group name (`@` followed by `[a-z0-9-]+`)?
pub fn is_media_group_name(s: &str) -> bool {
    s.strip_prefix('@').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'))
}

impl MediaSource {
    /// Parse one entry: a group name (`@…`) or an exact public hostname (§3.2).
    pub fn parse(s: &str) -> Result<MediaSource, String> {
        if s.starts_with('@') {
            if is_media_group_name(s) {
                Ok(MediaSource::Group(s.to_owned()))
            } else {
                Err(format!("`{s}` is not a media group name (`@` followed by [a-z0-9-])"))
            }
        } else {
            crate::rules::check_hostname(s).map(|()| MediaSource::Host(s.to_owned())).map_err(|e| format!("`{s}`: {e}"))
        }
    }
}

/// A validating decode: a group name or an exact public hostname. Whether a group exists
/// depends on the host's `media-groups.json` ([`Manifest::parse_with`] checks that).
impl<'de> Deserialize<'de> for MediaSource {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        MediaSource::parse(&s).map_err(serde::de::Error::custom)
    }
}

/// `media` (§3.2, §6.4). Its `Deserialize` checks the shape rules that need no host data:
/// only `images` and `video`, at most [`MAX_MEDIA_ENTRIES`] unique entries each, valid entries
/// ([`MediaSource`]), and only groups in `video` (v1.1). That a hostname needs the `network`
/// permission, the combined host count and group existence are manifest rules
/// ([`Manifest::parse`]).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
pub struct Media {
    /// Image sources.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<MediaSource>,
    /// Video sources (only `@steam-media` in v1.1).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub video: Vec<MediaSource>,
}

impl<'de> Deserialize<'de> for Media {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            #[serde(default)]
            images: Vec<MediaSource>,
            #[serde(default)]
            video: Vec<MediaSource>,
        }
        let raw: Raw = crate::strict::deserialize_object(d)?;
        for (name, list) in [("images", &raw.images), ("video", &raw.video)] {
            if list.len() > MAX_MEDIA_ENTRIES {
                return Err(serde::de::Error::custom(format!("`{name}` has at most {MAX_MEDIA_ENTRIES} entries")));
            }
            let mut seen = std::collections::HashSet::new();
            if let Some(dup) = list.iter().find(|s| !seen.insert(s.as_str())) {
                return Err(serde::de::Error::custom(format!("`{}` listed twice in `{name}`", dup.as_str())));
            }
        }
        if let Some(h) = raw.video.iter().find(|s| matches!(s, MediaSource::Host(_))) {
            return Err(serde::de::Error::custom(format!("in v1.1 `video` may contain only groups (`{}`)", h.as_str())));
        }
        Ok(Media { images: raw.images, video: raw.video })
    }
}

impl Media {
    /// Neither list has entries.
    pub fn is_empty(&self) -> bool {
        self.images.is_empty() && self.video.is_empty()
    }

    /// Distinct non-group hostnames of both lists, in order of appearance.
    pub fn hosts(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for s in self.images.iter().chain(&self.video) {
            if let MediaSource::Host(h) = s {
                if !out.contains(&h.as_str()) {
                    out.push(h);
                }
            }
        }
        out
    }

    /// Groups of both lists, distinct.
    pub fn groups(&self) -> Vec<&str> {
        let mut out: Vec<&str> = Vec::new();
        for s in self.images.iter().chain(&self.video) {
            if let MediaSource::Group(g) = s {
                if !out.contains(&g.as_str()) {
                    out.push(g);
                }
            }
        }
        out
    }

    /// May a renderer show an image from `host` (directly listed or a member of a listed
    /// group)?
    pub fn allows_image_host(&self, host: &str, groups: &MediaGroups) -> bool {
        allows(&self.images, host, groups)
    }

    /// May a renderer play video from `host`?
    pub fn allows_video_host(&self, host: &str, groups: &MediaGroups) -> bool {
        allows(&self.video, host, groups)
    }
}

/// May hostd fetch an image from `host` for this plugin right now (§3.2, §6.4)? The host must be
/// on `media.images` (directly or through a listed group), and a hostname that is also a `when`
/// network entry loads only while that toggle is on ([`Manifest::toggle_on`]: its value in
/// `settings`, or its default when `settings` does not hold it); otherwise the renderer draws the
/// placeholder. A manifest cannot gate a host that one of its media groups contains (it is refused
/// at parse), so a group member is never gated.
pub fn image_host_allowed(m: &Manifest, groups: &MediaGroups, settings: &Map<String, Value>, host: &str) -> bool {
    if !m.media.allows_image_host(host, groups) {
        return false;
    }
    let host = host.to_ascii_lowercase();
    match m.network.iter().find(|n| n.host == host).and_then(|n| n.when.as_deref()) {
        Some(toggle) => m.toggle_on(settings, toggle),
        None => true,
    }
}

fn allows(list: &[MediaSource], host: &str, groups: &MediaGroups) -> bool {
    list.iter().any(|s| match s {
        MediaSource::Host(h) => h.eq_ignore_ascii_case(host),
        MediaSource::Group(g) => groups.contains(g, &host.to_ascii_lowercase()),
    })
}

/// `launchOptions.vars[]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct LaunchVarDecl {
    /// Variable name (a key of the host allowlist).
    pub name: String,
    /// Anchored Rust regex every value must fully match.
    pub values: String,
}

/// `launchOptions.args[]`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct LaunchArgDecl {
    /// The argument, `^-[A-Za-z0-9_.=-]{1,32}$`.
    pub value: String,
}

/// `launchOptions` (§3.2).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct LaunchOptionsDecl {
    /// Managed variables.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub vars: Vec<LaunchVarDecl>,
    /// Managed arguments.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub args: Vec<LaunchArgDecl>,
}

impl LaunchOptionsDecl {
    /// The declared variable `name`.
    pub fn var(&self, name: &str) -> Option<&LaunchVarDecl> {
        self.vars.iter().find(|v| v.name == name)
    }

    /// Is `arg` a declared argument?
    pub fn has_arg(&self, arg: &str) -> bool {
        self.args.iter().any(|a| a.value == arg)
    }
}

/// A root action (`actions[]`, Phase D, §12). bathys-proto checks only this shape; hostd and
/// tools/review check `type` and `params` against `action-types.json`. Deserializing (catalog
/// metadata, §9.1) checks nothing: the client compares it with the validated manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionDecl {
    /// Action id.
    pub id: String,
    /// Title, shown at consent and approval.
    pub title: String,
    /// An action type id.
    pub r#type: String,
    /// The type's parameters (strings and numbers).
    pub params: Map<String, Value>,
}

/// A plugin-callable write the plugin calls (`steamWrites[]`, Phase D, §7.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SteamWrite {
    /// `Namespace.Method`.
    pub method: String,
    /// The write may run without a user action or an open surface.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
}

/// `look` (Phase D, §3.2): how the plugin is drawn inside Steam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    /// §6 trees everywhere.
    Bathysphere,
    /// Element trees and the plugin's CSS inside Steam (§6.8, §6.9), §6 trees elsewhere.
    Elements,
}

/// `upstream` (Phase D, §9.3): the Decky plugin this package is a fork of.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Upstream {
    /// `https://` URL of its repository.
    pub repo: String,
    /// The forked commit, 40 lowercase hex.
    pub commit: String,
}

// ---------------------------------------------------------------------------------------------
// Contributions
// ---------------------------------------------------------------------------------------------

/// `contributes` (§3.2). `themes` is reserved and refused in v1.1.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Contributes {
    /// Panels: the plugin's page in Home, the overlay and the web UI (L1).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub panels: Vec<PanelDef>,
    /// Sections on Steam's game page (L3; also shown on the plugin's L1 page).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub game_page_sections: Vec<GamePageSectionDef>,
    /// Sections on a game's page in Steam's store (Phase D, L3).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub store_page_sections: Vec<StorePageSectionDef>,
    /// Tabs in Steam's Quick Access menu (L3; also shown on the plugin's L1 page).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub quick_access_tabs: Vec<QuickAccessTabDef>,
    /// Entries in the library context menu (L3).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub library_context_menu: Vec<MenuEntryDef>,
    /// Commands (L1): run from Home, the overlay, the CLI or a binding.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<CommandDef>,
    /// Start the sandbox at session start and keep it running (a consent field).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub background: bool,
    /// gamescope looks / 3D LUTs (L0).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub looks: Vec<LookDef>,
    /// "Run this yourself" instructions (L1, a consent field).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub instructions: Vec<Instruction>,
    /// Full pages in Steam (Phase D, L3, a consent field).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub routes: Vec<RouteDef>,
}

impl Contributes {
    /// True when nothing is contributed (and `background` is false).
    pub fn is_empty(&self) -> bool {
        !self.background && ContributionKind::ALL.iter().all(|k| self.count(*k) == 0)
    }

    /// Number of contributions of `kind`.
    pub fn count(&self, kind: ContributionKind) -> usize {
        self.ids(kind).count()
    }

    /// Ids of the contributions of `kind`, in manifest order.
    pub fn ids(&self, kind: ContributionKind) -> Box<dyn Iterator<Item = &str> + '_> {
        match kind {
            ContributionKind::Panels => Box::new(self.panels.iter().map(|x| x.id.as_str())),
            ContributionKind::GamePageSections => Box::new(self.game_page_sections.iter().map(|x| x.id.as_str())),
            ContributionKind::StorePageSections => Box::new(self.store_page_sections.iter().map(|x| x.id.as_str())),
            ContributionKind::QuickAccessTabs => Box::new(self.quick_access_tabs.iter().map(|x| x.id.as_str())),
            ContributionKind::LibraryContextMenu => Box::new(self.library_context_menu.iter().map(|x| x.id.as_str())),
            ContributionKind::Commands => Box::new(self.commands.iter().map(|x| x.id.as_str())),
            ContributionKind::Looks => Box::new(self.looks.iter().map(|x| x.id.as_str())),
            ContributionKind::Instructions => Box::new(self.instructions.iter().map(|x| x.id.as_str())),
            ContributionKind::Routes => Box::new(self.routes.iter().map(|x| x.id.as_str())),
        }
    }
}

/// `contributes.panels[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PanelDef {
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Package-relative icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// `contributes.gamePageSections[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GamePageSectionDef {
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
}

/// `contributes.storePageSections[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StorePageSectionDef {
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Where on the store page the host draws it (default `bottomCenter`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<StorePosition>,
}

/// The six places a store-page section can sit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StorePosition {
    /// Top left.
    TopLeft,
    /// Top centre.
    TopCenter,
    /// Top right.
    TopRight,
    /// Bottom left.
    BottomLeft,
    /// Bottom centre (the default).
    BottomCenter,
    /// Bottom right.
    BottomRight,
}

/// `contributes.quickAccessTabs[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuickAccessTabDef {
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Package-relative icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
}

/// `contributes.libraryContextMenu[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MenuEntryDef {
    /// Contribution id.
    pub id: String,
    /// Menu label.
    pub label: String,
}

/// `contributes.commands[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandDef {
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
}

/// `contributes.looks[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookDef {
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
    /// Package-relative `.cube` 3D LUT under `assets/`.
    pub lut: String,
}

/// `contributes.routes[]` (Phase D, §7.3): a full page in Steam.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RouteDef {
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
    /// The route the frontend registers (`routerHook.addRoute`).
    pub path: String,
}

/// `contributes.instructions[]`: a "Run this yourself" card (§3.2, §8.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Instruction {
    /// Contribution id.
    pub id: String,
    /// Title.
    pub title: String,
    /// The card carries the red "Administrator command" banner.
    pub admin: bool,
    /// 1–12 steps.
    pub steps: Vec<InstructionStep>,
}

impl Instruction {
    /// hostd's `runsCode` flag of each step (§3.2).
    pub fn runs_code(&self) -> Vec<bool> {
        self.steps.iter().map(InstructionStep::runs_code).collect()
    }

    /// Does any step run code?
    pub fn any_runs_code(&self) -> bool {
        self.steps.iter().any(InstructionStep::runs_code)
    }
}

/// One instruction step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstructionStep {
    /// What to do (1–500 chars).
    pub text: String,
    /// A command to copy (printable ASCII, ≤ 1 KiB).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// An `https://` URL (printable ASCII, ≤ 512 chars).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// SHA-256 of what `url` downloads (64 lowercase hex).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl InstructionStep {
    /// hostd's "Downloads or runs code" flag ([`runs_code`]).
    pub fn runs_code(&self) -> bool {
        self.command.as_deref().is_some_and(instructions::runs_code)
    }
}

/// The kinds of list contributions in `contributes`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ContributionKind {
    /// `panels`
    Panels,
    /// `gamePageSections`
    GamePageSections,
    /// `storePageSections` (Phase D)
    StorePageSections,
    /// `quickAccessTabs`
    QuickAccessTabs,
    /// `libraryContextMenu`
    LibraryContextMenu,
    /// `commands`
    Commands,
    /// `looks`
    Looks,
    /// `instructions`
    Instructions,
    /// `routes` (Phase D)
    Routes,
}

impl ContributionKind {
    /// All list kinds in manifest order.
    pub const ALL: [ContributionKind; 9] = [
        ContributionKind::Panels,
        ContributionKind::GamePageSections,
        ContributionKind::StorePageSections,
        ContributionKind::QuickAccessTabs,
        ContributionKind::LibraryContextMenu,
        ContributionKind::Commands,
        ContributionKind::Looks,
        ContributionKind::Instructions,
        ContributionKind::Routes,
    ];

    /// The key under `contributes`.
    pub const fn json_name(self) -> &'static str {
        match self {
            ContributionKind::Panels => "panels",
            ContributionKind::GamePageSections => "gamePageSections",
            ContributionKind::StorePageSections => "storePageSections",
            ContributionKind::QuickAccessTabs => "quickAccessTabs",
            ContributionKind::LibraryContextMenu => "libraryContextMenu",
            ContributionKind::Commands => "commands",
            ContributionKind::Looks => "looks",
            ContributionKind::Instructions => "instructions",
            ContributionKind::Routes => "routes",
        }
    }

    /// Look a kind up by its `contributes` key.
    pub fn from_json_name(name: &str) -> Option<ContributionKind> {
        ContributionKind::ALL.into_iter().find(|k| k.json_name() == name)
    }

    /// The layer this kind implies (§3.3).
    pub const fn layer(self) -> Layer {
        match self {
            ContributionKind::Panels | ContributionKind::Commands | ContributionKind::Instructions => Layer::L1,
            ContributionKind::Looks => Layer::L0,
            ContributionKind::QuickAccessTabs
            | ContributionKind::GamePageSections
            | ContributionKind::StorePageSections
            | ContributionKind::LibraryContextMenu
            | ContributionKind::Routes => Layer::L3,
        }
    }

    /// Maximum number of entries of this kind.
    pub const fn max(self) -> usize {
        match self {
            ContributionKind::Instructions => MAX_INSTRUCTIONS,
            _ => MAX_CONTRIBUTIONS_PER_KIND,
        }
    }
}

/// A surface a plugin declares and draws a UI tree on (`panel`, `gamePageSection`,
/// `quickAccessTab`, `route`). [`Surface`] adds `modal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceKind {
    /// `panel`: the plugin's page in Home, the overlay and the web UI.
    Panel,
    /// `gamePageSection`: a section on a game's page; `ctx` carries the app.
    GamePageSection,
    /// `storePageSection` (Phase D): a section on a game's store page; `ctx` carries the app.
    StorePageSection,
    /// `quickAccessTab`: a Quick Access tab.
    QuickAccessTab,
    /// `route` (Phase D): a full page in Steam (§7.3).
    Route,
}

impl SurfaceKind {
    /// All declared surface kinds.
    pub const ALL: [SurfaceKind; 5] =
        [SurfaceKind::Panel, SurfaceKind::GamePageSection, SurfaceKind::StorePageSection, SurfaceKind::QuickAccessTab, SurfaceKind::Route];

    /// Wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            SurfaceKind::Panel => "panel",
            SurfaceKind::GamePageSection => "gamePageSection",
            SurfaceKind::StorePageSection => "storePageSection",
            SurfaceKind::QuickAccessTab => "quickAccessTab",
            SurfaceKind::Route => "route",
        }
    }

    /// Parse a wire name.
    pub fn from_name(s: &str) -> Option<SurfaceKind> {
        SurfaceKind::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The contribution list that declares surfaces of this kind.
    pub const fn contribution_kind(self) -> ContributionKind {
        match self {
            SurfaceKind::Panel => ContributionKind::Panels,
            SurfaceKind::GamePageSection => ContributionKind::GamePageSections,
            SurfaceKind::StorePageSection => ContributionKind::StorePageSections,
            SurfaceKind::QuickAccessTab => ContributionKind::QuickAccessTabs,
            SurfaceKind::Route => ContributionKind::Routes,
        }
    }

    /// The layer the in-Steam placement of this surface needs. Game-page sections and Quick Access
    /// tabs are L3 inside Steam but are *also* drawn on L1 (the plugin's page), §3.4.
    pub const fn layer(self) -> Layer {
        self.contribution_kind().layer()
    }

    /// Is `ctx` the app ctx `{appid, name, isShortcut, installed}` for this surface (§5.2)? The
    /// others get `{appid?}`.
    pub const fn has_app_ctx(self) -> bool {
        matches!(self, SurfaceKind::GamePageSection | SurfaceKind::StorePageSection)
    }
}

impl fmt::Display for SurfaceKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// The `surface` of runtime messages and surface ops (§5.2): a declared [`SurfaceKind`] or
/// `modal` (whose `id` is the `modalId` and which has no `inst`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Surface {
    /// `panel`
    Panel,
    /// `gamePageSection`
    GamePageSection,
    /// `storePageSection` (Phase D)
    StorePageSection,
    /// `quickAccessTab`
    QuickAccessTab,
    /// `route` (Phase D)
    Route,
    /// `modal`
    Modal,
}

impl Surface {
    /// All surfaces in §5.2 order.
    pub const ALL: [Surface; 6] =
        [Surface::Panel, Surface::GamePageSection, Surface::StorePageSection, Surface::QuickAccessTab, Surface::Route, Surface::Modal];

    /// Wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            Surface::Panel => "panel",
            Surface::GamePageSection => "gamePageSection",
            Surface::StorePageSection => "storePageSection",
            Surface::QuickAccessTab => "quickAccessTab",
            Surface::Route => "route",
            Surface::Modal => "modal",
        }
    }

    /// Parse a wire name.
    pub fn from_name(s: &str) -> Option<Surface> {
        Surface::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The declared kind, `None` for `modal`.
    pub const fn kind(self) -> Option<SurfaceKind> {
        match self {
            Surface::Panel => Some(SurfaceKind::Panel),
            Surface::GamePageSection => Some(SurfaceKind::GamePageSection),
            Surface::StorePageSection => Some(SurfaceKind::StorePageSection),
            Surface::QuickAccessTab => Some(SurfaceKind::QuickAccessTab),
            Surface::Route => Some(SurfaceKind::Route),
            Surface::Modal => None,
        }
    }

    /// Is this `modal`?
    pub const fn is_modal(self) -> bool {
        matches!(self, Surface::Modal)
    }
}

impl From<SurfaceKind> for Surface {
    fn from(k: SurfaceKind) -> Surface {
        match k {
            SurfaceKind::Panel => Surface::Panel,
            SurfaceKind::GamePageSection => Surface::GamePageSection,
            SurfaceKind::StorePageSection => Surface::StorePageSection,
            SurfaceKind::QuickAccessTab => Surface::QuickAccessTab,
            SurfaceKind::Route => Surface::Route,
        }
    }
}

impl PartialEq<SurfaceKind> for Surface {
    fn eq(&self, other: &SurfaceKind) -> bool {
        self.kind() == Some(*other)
    }
}

impl fmt::Display for Surface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

// ---------------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------------

/// One `select` option (also used by UI `select` and `chips` nodes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectOption {
    /// Stored value.
    pub value: String,
    /// Shown label.
    pub label: String,
}

/// A setting definition (`settings[]`, §3.2). The settings form in Home, the overlay and the web
/// UI is generated from these; a `setting` UI node draws one (§6.2).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum SettingDef {
    /// On/off switch.
    Toggle {
        /// Setting key.
        key: String,
        /// Label.
        label: String,
        /// Initial value.
        default: bool,
    },
    /// Number in `[min, max]` moved in `step`s.
    Slider {
        /// Setting key.
        key: String,
        /// Label.
        label: String,
        /// Lowest value.
        #[serde(serialize_with = "ser_num")]
        min: f64,
        /// Highest value (> `min`).
        #[serde(serialize_with = "ser_num")]
        max: f64,
        /// Step (> 0).
        #[serde(serialize_with = "ser_num")]
        step: f64,
        /// Initial value in `[min, max]`.
        #[serde(serialize_with = "ser_num")]
        default: f64,
    },
    /// One of a fixed list of strings.
    Select {
        /// Setting key.
        key: String,
        /// Label.
        label: String,
        /// Options (1–64, unique values).
        options: Vec<SelectOption>,
        /// Initial value; one of `options[].value`.
        default: String,
    },
    /// Free text (≤ 1024 characters).
    Text {
        /// Setting key.
        key: String,
        /// Label.
        label: String,
        /// Initial value.
        default: String,
    },
}

/// Decodes one definition by the manifest rules (§3.2), so a `SettingDef` read from another
/// message (`plugins.list`) is always valid.
impl<'de> Deserialize<'de> for SettingDef {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(d)?;
        let mut defs = parse_settings(&Value::Array(vec![v])).map_err(serde::de::Error::custom)?;
        defs.pop().ok_or_else(|| serde::de::Error::custom("no setting definition"))
    }
}

/// `deserialize_with` for a whole `settings` array ([`parse_settings`]: the count and key
/// uniqueness too).
pub fn deserialize_settings<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<SettingDef>, D::Error> {
    let v = Value::deserialize(d)?;
    parse_settings(&v).map_err(serde::de::Error::custom)
}

fn ser_num<S: Serializer>(n: &f64, s: S) -> Result<S::Ok, S::Error> {
    number_value(*n).serialize(s)
}

/// Why a value is not acceptable for a setting ([`SettingDef::check_value`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid value for setting `{key}`: {reason}")]
pub struct InvalidSettingValue {
    /// Setting key.
    pub key: String,
    /// Reason.
    pub reason: String,
}

impl SettingDef {
    /// Setting key.
    pub fn key(&self) -> &str {
        match self {
            SettingDef::Toggle { key, .. }
            | SettingDef::Slider { key, .. }
            | SettingDef::Select { key, .. }
            | SettingDef::Text { key, .. } => key,
        }
    }

    /// Label.
    pub fn label(&self) -> &str {
        match self {
            SettingDef::Toggle { label, .. }
            | SettingDef::Slider { label, .. }
            | SettingDef::Select { label, .. }
            | SettingDef::Text { label, .. } => label,
        }
    }

    /// The `type` name.
    pub fn type_name(&self) -> &'static str {
        match self {
            SettingDef::Toggle { .. } => "toggle",
            SettingDef::Slider { .. } => "slider",
            SettingDef::Select { .. } => "select",
            SettingDef::Text { .. } => "text",
        }
    }

    /// Is this a `toggle`?
    pub fn is_toggle(&self) -> bool {
        matches!(self, SettingDef::Toggle { .. })
    }

    /// The default as JSON. Integral slider values are written as JSON integers.
    pub fn default_value(&self) -> Value {
        match self {
            SettingDef::Toggle { default, .. } => Value::Bool(*default),
            SettingDef::Slider { default, .. } => number_value(*default),
            SettingDef::Select { default, .. } | SettingDef::Text { default, .. } => Value::String(default.clone()),
        }
    }

    /// Check a value a user (via `plugin.settings.set` or `ui.setting`) wants to store and return
    /// it normalized. Slider values must be numbers in `[min, max]`; select values one of the
    /// options; text at most [`MAX_TEXT_SETTING_CHARS`] characters without control characters.
    /// `null` is never a value.
    pub fn check_value(&self, v: &Value) -> Result<Value, InvalidSettingValue> {
        let err = |reason: String| InvalidSettingValue { key: self.key().to_owned(), reason };
        match self {
            SettingDef::Toggle { .. } => match v {
                Value::Bool(b) => Ok(Value::Bool(*b)),
                _ => Err(err("expected a boolean".into())),
            },
            SettingDef::Slider { min, max, .. } => match v.as_f64() {
                Some(n) if v.is_number() && n >= *min && n <= *max => Ok(number_value(n)),
                Some(n) if v.is_number() => Err(err(format!("{n} is outside [{min}, {max}]"))),
                _ => Err(err("expected a number".into())),
            },
            SettingDef::Select { options, .. } => match v.as_str() {
                Some(s) if options.iter().any(|o| o.value == s) => Ok(Value::String(s.to_owned())),
                Some(s) => Err(err(format!("`{s}` is not one of the options"))),
                None => Err(err("expected a string".into())),
            },
            SettingDef::Text { .. } => match v.as_str() {
                Some(s) if crate::rules::char_len(s) > MAX_TEXT_SETTING_CHARS => {
                    Err(err(format!("longer than {MAX_TEXT_SETTING_CHARS} characters")))
                }
                Some(s) if crate::rules::has_control(s) => Err(err("must not contain control characters".into())),
                Some(s) => Ok(Value::String(s.to_owned())),
                None => Err(err("expected a string".into())),
            },
        }
    }
}

/// JSON number for `n`, as an integer when `n` is integral and fits the safe integer range.
pub(crate) fn number_value(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 9.007_199_254_740_992e15 {
        Value::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map(Value::Number).unwrap_or(Value::Null)
    }
}

#[cfg(test)]
mod tests;
