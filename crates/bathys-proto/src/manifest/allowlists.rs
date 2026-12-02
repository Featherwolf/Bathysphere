// SPDX-License-Identifier: MIT
//! Host-maintained lists the manifest is checked against (§3.2): the launch-variable allowlist
//! (`crates/bathys-steam/launch-vars.json`, compiled into hostd) and the media host groups
//! (`$prefix/share/bathysphere/media-groups.json`).
//!
//! The files live outside this crate; this module has their types, strict loaders, the CI
//! denylist check for launch variables, and the v1.1 contents as built-in defaults
//! ([`LaunchVarAllowlist::builtin`], [`MediaGroups::builtin`]) that [`super::Manifest::parse`]
//! uses when no file is given.

use std::collections::BTreeMap;

use regex::{Regex, RegexBuilder};
use serde::{Deserialize, Serialize};

/// `schema` of `launch-vars.json`.
pub const LAUNCH_VARS_SCHEMA: &str = "bathysphere.launch-vars/1";
/// `schema` of `media-groups.json`.
pub const MEDIA_GROUPS_SCHEMA: &str = "bathysphere.media-groups/1";
/// The only media group in v1.1.
pub const STEAM_MEDIA: &str = "@steam-media";

/// Size limit for compiling a `values` pattern (`RegexBuilder::size_limit`, §3.2).
pub const VALUES_REGEX_SIZE_LIMIT: usize = 1024 * 1024;
/// Maximum length of a `values` pattern.
pub const MAX_VALUES_PATTERN_CHARS: usize = 256;
/// Maximum length of a launch-option value hostd writes.
pub const MAX_LAUNCH_VALUE_BYTES: usize = 128;

/// The launch variables v1.1 allows (the ones OXP3Deck needs), in §3.2 order.
pub const V1_1_LAUNCH_VARS: &[&str] =
    &["XESS", "XESS_FG", "XESS_LOG", "MESA", "force_vk_vendor", "FSR", "FSR_FG", "WINEDLLOVERRIDES", "DXVK_CONFIG"];

/// Prefixes no allowlist key may start with (ASCII case-insensitive; the CI denylist of §3.2).
pub const DENIED_VAR_PREFIXES: &[&str] = &[
    "LD_",
    "BASH_",
    "PYTHON",
    "PERL",
    "RUBY",
    "NODE_",
    "GIO_",
    "GTK_",
    "QT_",
    "XDG_",
    "DBUS_",
    "STEAM_",
    "PRESSURE_VESSEL_",
    "__EGL_",
    "__GLX_",
    "LIBGL_",
    "GST_",
    "MANGOHUD",
    "PROTON_LOG",
    "PROTON_REMOTE_DEBUG",
    "DOTNET_",
    "COMPLUS_",
    "CORECLR_",
    "MONO_",
    "MALLOC_",
    "VK_LOADER_",
    "VKBASALT",
    "LUA_INIT",
];

/// Names no allowlist key may equal (ASCII case-insensitive).
pub const DENIED_VAR_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    "SHELL",
    "ENV",
    "IFS",
    "TMPDIR",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XAUTHORITY",
    "WINEDEBUG",
    "WINEDLLPATH",
    "WINEPREFIX",
    "WINELOADER",
    "WINESERVER",
    "GCONV_PATH",
    "LOCPATH",
    "GLIBC_TUNABLES",
    "SDL_DYNAMIC_API",
    "JAVA_TOOL_OPTIONS",
    "_JAVA_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "VK_INSTANCE_LAYERS",
    "ENABLE_VKBASALT",
    "VK_ICD_FILENAMES",
    "VK_DRIVER_FILES",
    "VK_ADD_DRIVER_FILES",
    "VK_LAYER_PATH",
    "VK_ADD_LAYER_PATH",
    "VK_IMPLICIT_LAYER_PATH",
    "VK_EXPLICIT_LAYER_PATH",
];

/// Is `name` on the §3.2 denylist for launch-variable allowlist keys?
pub fn is_denied_launch_var(name: &str) -> bool {
    let up = name.to_ascii_uppercase();
    DENIED_VAR_PREFIXES.iter().any(|p| up.starts_with(p)) || DENIED_VAR_NAMES.iter().any(|n| up == *n)
}

/// Environment variable name syntax: `^[A-Za-z_][A-Za-z0-9_]*$`, at most 128 bytes.
pub fn is_env_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty()
        && b.len() <= 128
        && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// Characters a launch-option value may contain: `^[A-Za-z0-9_.,:=+@^-]{1,128}$` (§3.2).
pub fn is_launch_value(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_LAUNCH_VALUE_BYTES && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.,:=+@^-".contains(&b))
}

/// Why a `values` pattern is not acceptable.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ValuesPatternError {
    /// Longer than [`MAX_VALUES_PATTERN_CHARS`], not printable ASCII, or not anchored.
    #[error("{0}")]
    Form(&'static str),
    /// It does not compile with the Rust `regex` crate under the 1 MiB size limit.
    #[error("does not compile as a Rust regex within the 1 MiB size limit: {0}")]
    Compile(String),
}

/// Check and compile a `values` pattern (§3.2): an anchored regex (starts with `^`, ends with `$`)
/// of at most 256 chars of printable ASCII in Rust `regex` syntax, compiled as `^(?:` + values +
/// `)$` with `size_limit(1 MiB)`.
pub fn compile_values(values: &str) -> Result<Regex, ValuesPatternError> {
    if values.len() > MAX_VALUES_PATTERN_CHARS {
        return Err(ValuesPatternError::Form("must be at most 256 characters"));
    }
    if !crate::rules::is_printable_ascii(values) {
        return Err(ValuesPatternError::Form("must be printable ASCII"));
    }
    if !values.starts_with('^') || !values.ends_with('$') || values.len() < 2 {
        return Err(ValuesPatternError::Form("must be anchored: start with `^` and end with `$`"));
    }
    RegexBuilder::new(&format!("^(?:{values})$"))
        .size_limit(VALUES_REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| ValuesPatternError::Compile(e.to_string()))
}

/// One entry of `launch-vars.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchVarEntry {
    /// Why the host allows it (reviewed by a maintainer).
    pub reason: String,
    /// Optional host-side narrowing of the values (a `values` pattern).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub values: Option<String>,
}

/// `launch-vars.json` (`bathysphere.launch-vars/1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaunchVarAllowlist {
    /// Always [`LAUNCH_VARS_SCHEMA`].
    pub schema: String,
    /// Allowed names → entry.
    pub vars: BTreeMap<String, LaunchVarEntry>,
}

/// A problem in a host allowlist file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{field}: {reason}")]
pub struct AllowlistError {
    /// Where.
    pub field: String,
    /// Why.
    pub reason: String,
}

fn aerr(field: impl Into<String>, reason: impl Into<String>) -> AllowlistError {
    AllowlistError { field: field.into(), reason: reason.into() }
}

impl LaunchVarAllowlist {
    /// The v1.1 list ([`V1_1_LAUNCH_VARS`]) without host-side value narrowing, used when hostd's
    /// compiled-in file is not given.
    pub fn builtin() -> LaunchVarAllowlist {
        LaunchVarAllowlist {
            schema: LAUNCH_VARS_SCHEMA.into(),
            vars: V1_1_LAUNCH_VARS
                .iter()
                .map(|n| ((*n).to_owned(), LaunchVarEntry { reason: "OXP3Deck (SPEC §3.2 v1.1 list)".into(), values: None }))
                .collect(),
        }
    }

    /// Parse and [`check`](Self::check) `launch-vars.json`.
    pub fn parse(json: &str) -> Result<LaunchVarAllowlist, AllowlistError> {
        let v: LaunchVarAllowlist = serde_json::from_str(json).map_err(|e| aerr("(root)", e.to_string()))?;
        v.check()?;
        Ok(v)
    }

    /// The CI check of §3.2/§10: schema id, name syntax, no key on the denylist, non-blank
    /// reasons, and every `values` a compiling anchored pattern.
    pub fn check(&self) -> Result<(), AllowlistError> {
        if self.schema != LAUNCH_VARS_SCHEMA {
            return Err(aerr("schema", format!("must be {LAUNCH_VARS_SCHEMA}")));
        }
        for (name, e) in &self.vars {
            let f = format!("vars.{name}");
            if !is_env_name(name) {
                return Err(aerr(f, "not an environment variable name"));
            }
            if is_denied_launch_var(name) {
                return Err(aerr(f, "is on the launch-variable denylist (SPEC §3.2)"));
            }
            if e.reason.trim().is_empty() || crate::rules::has_control(&e.reason) {
                return Err(aerr(format!("{f}.reason"), "must be non-blank text"));
            }
            if let Some(values) = &e.values {
                compile_values(values).map_err(|err| aerr(format!("{f}.values"), err.to_string()))?;
            }
        }
        Ok(())
    }

    /// The entry for `name` (exact comparison).
    pub fn get(&self, name: &str) -> Option<&LaunchVarEntry> {
        self.vars.get(name)
    }

    /// May hostd write `value` for `name`? It must match the manifest's `values`
    /// (`manifest_values`), the allowlist entry's `values` (if any) and [`is_launch_value`].
    /// Patterns that do not compile refuse every value (fail closed).
    pub fn value_allowed(&self, name: &str, manifest_values: &str, value: &str) -> bool {
        let Some(entry) = self.get(name) else { return false };
        if !is_launch_value(value) {
            return false;
        }
        let matches = |p: &str| compile_values(p).is_ok_and(|r| r.is_match(value));
        matches(manifest_values) && entry.values.as_deref().is_none_or(matches)
    }
}

/// `media-groups.json` (`bathysphere.media-groups/1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaGroups {
    /// Always [`MEDIA_GROUPS_SCHEMA`].
    pub schema: String,
    /// Group name (`@…`) → member hosts.
    pub groups: BTreeMap<String, Vec<String>>,
}

impl MediaGroups {
    /// The v1.1 groups: `@steam-media` with Valve's 27 media hosts (§3.2).
    pub fn builtin() -> MediaGroups {
        let mut hosts = Vec::new();
        for sub in ["shared", "cdn", "video", "clan", "store"] {
            for cdn in ["akamai.", "fastly.", "cloudflare.", "edgecast.", ""] {
                hosts.push(format!("{sub}.{cdn}steamstatic.com"));
            }
        }
        hosts.push("steamcdn-a.akamaihd.net".into());
        hosts.push("steamstore-a.akamaihd.net".into());
        MediaGroups { schema: MEDIA_GROUPS_SCHEMA.into(), groups: [(STEAM_MEDIA.to_owned(), hosts)].into_iter().collect() }
    }

    /// Parse and [`check`](Self::check) `media-groups.json`.
    pub fn parse(json: &str) -> Result<MediaGroups, AllowlistError> {
        let v: MediaGroups = serde_json::from_str(json).map_err(|e| aerr("(root)", e.to_string()))?;
        v.check()?;
        Ok(v)
    }

    /// Schema id, group names `@[a-z0-9-]+`, members valid unique hostnames, at least one member.
    pub fn check(&self) -> Result<(), AllowlistError> {
        if self.schema != MEDIA_GROUPS_SCHEMA {
            return Err(aerr("schema", format!("must be {MEDIA_GROUPS_SCHEMA}")));
        }
        for (name, hosts) in &self.groups {
            let f = format!("groups.{name}");
            let ok_name = name
                .strip_prefix('@')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'));
            if !ok_name {
                return Err(aerr(f, "group names are `@` followed by [a-z0-9-]"));
            }
            if hosts.is_empty() {
                return Err(aerr(f, "a group needs at least one host"));
            }
            let mut seen = std::collections::HashSet::new();
            for (i, h) in hosts.iter().enumerate() {
                if crate::rules::check_hostname(h).is_err() || !seen.insert(h) {
                    return Err(aerr(format!("{f}[{i}]"), "must be a unique public hostname"));
                }
            }
        }
        Ok(())
    }

    /// Members of `group`.
    pub fn members(&self, group: &str) -> Option<&[String]> {
        self.groups.get(group).map(Vec::as_slice)
    }

    /// Is `host` a member of `group`?
    pub fn contains(&self, group: &str, host: &str) -> bool {
        self.members(group).is_some_and(|m| m.iter().any(|h| h == host))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec() -> &'static str {
        include_str!("../../../../docs/spec/SPEC.md")
    }

    #[test]
    fn v1_1_launch_vars_match_spec() {
        let s = spec();
        let start = s.find("v1.1 holds the\n    variables OXP3Deck needs:").expect("launch-vars sentence");
        let sentence = s[start..].split("A CI check").next().unwrap();
        let names: Vec<&str> = sentence.split('`').skip(1).step_by(2).collect();
        assert_eq!(names, V1_1_LAUNCH_VARS);
        let builtin = LaunchVarAllowlist::builtin();
        builtin.check().unwrap();
        assert_eq!(builtin.vars.len(), V1_1_LAUNCH_VARS.len());
    }

    #[test]
    fn denylist_matches_spec_regexes() {
        let s = spec();
        let start = s.find("A CI check refuses any key of that file matching").unwrap();
        let text = &s[start..s[start..].find("`values`: an anchored").unwrap() + start];
        let spans: Vec<&str> = text.split('`').skip(1).step_by(2).collect();
        assert_eq!(spans.len(), 3, "{spans:?}");
        let inner = |p: &str| -> Vec<String> {
            let body = p.trim_start_matches('^').trim_end_matches('$');
            let (prefix, alts) = match body.split_once('(') {
                Some((pre, rest)) => (pre.to_owned(), rest.trim_end_matches(')').to_owned()),
                None => (String::new(), body.to_owned()),
            };
            alts.split('|').map(|a| format!("{prefix}{a}")).collect()
        };
        assert!(spans[0].ends_with(')') && !spans[0].ends_with(")$"), "prefix list");
        assert_eq!(inner(spans[0]), DENIED_VAR_PREFIXES);
        let mut names = inner(spans[1]);
        names.extend(inner(spans[2]));
        assert_eq!(names, DENIED_VAR_NAMES);
        for n in V1_1_LAUNCH_VARS {
            assert!(!is_denied_launch_var(n), "{n}");
        }
        for bad in
            ["LD_PRELOAD", "ld_preload", "Path", "PROTON_LOG", "PROTON_LOG_DIR", "VK_DRIVER_FILES", "vk_icd_filenames", "STEAM_COMPAT_X"]
        {
            assert!(is_denied_launch_var(bad), "{bad}");
        }
        assert!(!is_denied_launch_var("VK_DRIVER_FILES_X"));
        let mut l = LaunchVarAllowlist::builtin();
        l.vars.insert("LD_PRELOAD".into(), LaunchVarEntry { reason: "x".into(), values: None });
        assert!(l.check().unwrap_err().reason.contains("denylist"));
    }

    #[test]
    fn values_patterns() {
        assert!(compile_values("^(0|1)$").unwrap().is_match("1"));
        assert!(!compile_values("^(0|1)$").unwrap().is_match("10"), "full match");
        assert!(!compile_values("^0|1$").unwrap().is_match("01"), "wrapped as ^(?:…)$");
        assert!(compile_values("^-1$").is_ok());
        assert!(matches!(compile_values("(0|1)$"), Err(ValuesPatternError::Form(_))));
        assert!(matches!(compile_values("^(0|1)"), Err(ValuesPatternError::Form(_))));
        assert!(matches!(compile_values("^(0|1$"), Err(ValuesPatternError::Compile(_))));
        assert!(matches!(compile_values("^é$"), Err(ValuesPatternError::Form(_))));
        assert!(matches!(compile_values(&format!("^{}$", "a".repeat(255))), Err(ValuesPatternError::Form(_))));
        // Compiles in general but not under the 1 MiB size limit.
        assert!(matches!(compile_values("^(\\w{100}){100}$"), Err(ValuesPatternError::Compile(_))));
        let l = LaunchVarAllowlist::builtin();
        assert!(l.value_allowed("XESS", "^(0|1)$", "1"));
        assert!(!l.value_allowed("XESS", "^(0|1)$", "2"));
        assert!(!l.value_allowed("NOPE", "^.*$", "1"));
        assert!(!l.value_allowed("XESS", "^.*$", "a b"), "value charset");
        assert!(!l.value_allowed("XESS", "^.*$", &"a".repeat(129)));
        assert!(is_launch_value("dxgi=n,b"));
        assert!(!is_launch_value("a;b"));
    }

    #[test]
    fn media_groups() {
        let g = MediaGroups::builtin();
        g.check().unwrap();
        let members = g.members(STEAM_MEDIA).unwrap();
        assert_eq!(members.len(), 27);
        assert!(g.contains(STEAM_MEDIA, "shared.akamai.steamstatic.com"));
        assert!(g.contains(STEAM_MEDIA, "cdn.steamstatic.com"));
        assert!(g.contains(STEAM_MEDIA, "steamstore-a.akamaihd.net"));
        let s = spec();
        assert!(s.contains("v1.1 members: the 25 hosts\n  `{shared,cdn,video,clan,store}.{akamai.,fastly.,cloudflare.,edgecast.,}steamstatic.com`, plus\n  `steamcdn-a.akamaihd.net` and `steamstore-a.akamaihd.net`"));
        let json = serde_json::to_string(&g).unwrap();
        assert_eq!(MediaGroups::parse(&json).unwrap(), g);
        assert!(MediaGroups::parse(r#"{"schema":"bathysphere.media-groups/1","groups":{"steam":["a.example"]}}"#).is_err());
        assert!(MediaGroups::parse(r#"{"schema":"bathysphere.media-groups/1","groups":{"@x":["localhost"]}}"#).is_err());
        assert!(MediaGroups::parse(r#"{"schema":"bathysphere.media-groups/1","groups":{},"extra":1}"#).is_err());
    }
}
