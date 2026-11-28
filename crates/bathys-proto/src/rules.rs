// SPDX-License-Identifier: MIT
//! Syntactic rules shared by the manifest, UI tree, broker, API and catalog validators.
//!
//! Each check is written by hand (no regex engine) and mirrors one pattern in `schemas/*.json`.
//! The pattern is quoted in the doc comment of each function; `tests/schemas.rs` runs the shared
//! fixtures through both, so a divergence between the two shows up as a test failure.
//!
//! Conventions (SPEC "Conventions"): a limit written in chars counts Unicode scalar values
//! ([`char_len`]), a limit in bytes counts UTF-8 bytes (`str::len`). "No control characters" means
//! no code point of General_Category Cc, Cf, Zl, Zp, Co, Cs or Cn ([`is_control`], from the
//! tables in `unicode_tables.rs`).

use unicode_normalization::UnicodeNormalization;

use crate::unicode_tables::{CONTROL_RANGES, FORMAT_RANGES};

/// Maximum length of a plugin id (§3.2).
pub(crate) const MAX_PLUGIN_ID_LEN: usize = 128;
/// Maximum length of a package-relative path.
pub(crate) const MAX_REL_PATH_LEN: usize = 256;
/// Maximum length of a hostname (RFC 1035).
pub(crate) const MAX_HOSTNAME_LEN: usize = 253;
/// Maximum length of a `source` URL and of instruction URLs (§3.2).
pub(crate) const MAX_URL_LEN: usize = 512;
/// Maximum length of a URL a plugin fetches, opens or shows (§5.3, §5.4, §6.2): 2,048 bytes.
pub const MAX_WEB_URL_BYTES: usize = 2048;

/// The Unicode version of the "no control characters" tables.
pub const UNICODE_VERSION: &str = crate::unicode_tables::UNICODE_VERSION;

/// Hostname suffixes that never name a public host (§3.2 plus RFC 6761 / RFC 8375 relatives).
pub(crate) const PRIVATE_HOST_SUFFIXES: &[&str] = &["localhost", "local", "internal", "lan", "localdomain", "home.arpa"];

fn is_lower_alnum(b: u8) -> bool {
    b.is_ascii_lowercase() || b.is_ascii_digit()
}

/// Plugin id: `^[a-z0-9]+(\.[a-z0-9-]+){2,}$`, at most 128 characters.
pub(crate) fn is_plugin_id(s: &str) -> bool {
    if s.is_empty() || s.len() > MAX_PLUGIN_ID_LEN {
        return false;
    }
    let mut parts = s.split('.');
    let first = parts.next().unwrap_or_default();
    if first.is_empty() || !first.bytes().all(is_lower_alnum) {
        return false;
    }
    let mut rest = 0usize;
    for part in parts {
        if part.is_empty() || !part.bytes().all(|b| is_lower_alnum(b) || b == b'-') {
            return false;
        }
        rest += 1;
    }
    rest >= 2
}

/// Contribution id: `^[a-z0-9][a-z0-9-]{0,47}$`.
pub(crate) fn is_contribution_id(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 48 && is_lower_alnum(b[0]) && b[1..].iter().all(|&c| is_lower_alnum(c) || c == b'-')
}

/// Setting key: `^[a-zA-Z][a-zA-Z0-9_]{0,31}$`.
pub(crate) fn is_setting_key(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 32 && b[0].is_ascii_alphabetic() && b[1..].iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Category: `^[a-z0-9][a-z0-9-]{0,31}$`.
pub(crate) fn is_category(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && b.len() <= 32 && is_lower_alnum(b[0]) && b[1..].iter().all(|&c| is_lower_alnum(c) || c == b'-')
}

/// One DNS label: `[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?`.
fn is_label(l: &str) -> bool {
    let b = l.as_bytes();
    !b.is_empty()
        && b.len() <= 63
        && is_lower_alnum(b[0])
        && is_lower_alnum(b[b.len() - 1])
        && b.iter().all(|&c| is_lower_alnum(c) || c == b'-')
}

/// Network host (§3.2): exact lowercase hostname with at least two labels whose last label starts
/// with a letter (so no IPv4 literal), no wildcard, port, IPv6 literal or trailing dot, at most
/// 253 characters, and not under a private suffix ([`PRIVATE_HOST_SUFFIXES`]).
///
/// Schema: `^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z](?:[a-z0-9-]{0,61}[a-z0-9])?$` and
/// not `(^|\.)(localhost|local|internal|lan|localdomain|home\.arpa)$`.
pub(crate) fn check_hostname(s: &str) -> Result<(), &'static str> {
    if s.is_empty() || s.len() > MAX_HOSTNAME_LEN {
        return Err("must be 1 to 253 characters");
    }
    if s.contains('*') {
        return Err("wildcards are not allowed; list each exact host");
    }
    if s.contains(':') {
        return Err("ports and IPv6 literals are not allowed; hosts are always https on port 443");
    }
    if s.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err("must be lowercase");
    }
    let labels: Vec<&str> = s.split('.').collect();
    if labels.len() < 2 {
        return Err("must be a fully qualified hostname with at least two labels (no `localhost`)");
    }
    if !labels.iter().all(|l| is_label(l)) {
        return Err("each label must be 1 to 63 of [a-z0-9-], not starting or ending with `-`");
    }
    let last = labels[labels.len() - 1];
    if !last.as_bytes()[0].is_ascii_lowercase() {
        return Err("IP addresses are not allowed; use a hostname");
    }
    for suffix in PRIVATE_HOST_SUFFIXES {
        if s == *suffix || s.ends_with(&format!(".{suffix}")) {
            return Err("local or private network names are not allowed");
        }
    }
    Ok(())
}

/// Is `s` a valid public hostname (§3.2 rules)?
pub fn is_hostname(s: &str) -> bool {
    check_hostname(s).is_ok()
}

/// One package path segment: `[A-Za-z0-9_-][A-Za-z0-9._-]*`.
pub(crate) fn is_path_segment(seg: &str) -> bool {
    let b = seg.as_bytes();
    !b.is_empty()
        && (b[0].is_ascii_alphanumeric() || b[0] == b'_' || b[0] == b'-')
        && b.iter().all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

/// Package-relative path: `^SEG(?:/SEG)*$` with `SEG` as in [`is_path_segment`], at most 256
/// characters. This rejects absolute paths, `.`/`..` segments, hidden files, empty segments,
/// backslashes and anything outside the package name charset of §3.1.
pub(crate) fn check_rel_path(s: &str) -> Result<(), &'static str> {
    if s.is_empty() || s.len() > MAX_REL_PATH_LEN {
        return Err("must be 1 to 256 characters");
    }
    if s.starts_with('/') {
        return Err("must be relative to the package root, not absolute");
    }
    if s.split('/').any(|seg| seg == ".." || seg == ".") {
        return Err("must stay inside the package (no `.` or `..` segments)");
    }
    if !s.split('/').all(is_path_segment) {
        return Err("segments must match [A-Za-z0-9_-][A-Za-z0-9._-]* (no empty or hidden segments)");
    }
    Ok(())
}

/// Is `s` a valid package path (§3.2)?
pub fn is_package_path(s: &str) -> bool {
    check_rel_path(s).is_ok()
}

/// Is `s` a package path of a raster image (`.png`, `.jpg`, `.jpeg`, `.webp`)?
pub(crate) fn is_image_path(s: &str) -> bool {
    is_package_path(s) && s.rsplit_once('.').is_some_and(|(_, e)| ["png", "jpg", "jpeg", "webp"].contains(&e))
}

/// Manifest `source` URL: `^https://[A-Za-z0-9.-]+(?::[0-9]{1,5})?(?:/[\x21-\x7E]*)?$`, at most
/// 512 chars.
pub(crate) fn is_https_url(s: &str) -> bool {
    if s.len() > MAX_URL_LEN {
        return false;
    }
    let Some(rest) = s.strip_prefix("https://") else {
        return false;
    };
    let host_end = rest.find([':', '/']).unwrap_or(rest.len());
    let host = &rest[..host_end];
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') {
        return false;
    }
    let mut rest = &rest[host_end..];
    if let Some(after) = rest.strip_prefix(':') {
        let port_end = after.find('/').unwrap_or(after.len());
        let port = &after[..port_end];
        if port.is_empty() || port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        rest = &after[port_end..];
    }
    if rest.is_empty() {
        return true;
    }
    rest.starts_with('/') && rest.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// What a plugin may write after the host of a web URL: nothing, or `/`, `?` or `#` followed by
/// visible ASCII except `\`.
fn url_tail_ok(tail: &str) -> bool {
    tail.is_empty() || (tail.starts_with(['/', '?', '#']) && tail.bytes().all(|b| (0x21..=0x7e).contains(&b) && b != b'\\'))
}

/// A web URL split into its parts ([`parse_web_url`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebUrl<'a> {
    /// The host, lowercased.
    pub host: String,
    /// The explicit port, if any.
    pub port: Option<u16>,
    /// Everything after the authority (`/path?query#fragment`), possibly empty.
    pub tail: &'a str,
}

impl WebUrl<'_> {
    /// Does the URL carry a query or a fragment?
    pub fn has_query_or_fragment(&self) -> bool {
        self.tail.contains(['?', '#'])
    }
}

/// Parse a URL a plugin fetches (§5.4), opens (§5.3 `ui.openUrl`) or shows (§6.2 remote images):
/// `https://` only, at most `max_bytes`, no userinfo, a host that passes the §3.2 hostname rules
/// after ASCII lowercasing (so no IP literals), an optional decimal port, and a tail of visible
/// ASCII without `\` (so WHATWG parsers cannot read a different host out of it).
pub fn parse_web_url(s: &str, max_bytes: usize) -> Result<WebUrl<'_>, &'static str> {
    if s.len() > max_bytes {
        return Err("URL is too long");
    }
    let rest = s.strip_prefix("https://").ok_or("must be an https:// URL")?;
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    if authority.contains('@') {
        return Err("URL must not carry a user name or password");
    }
    if authority.contains('\\') || !url_tail_ok(tail) {
        return Err("URL may contain only visible ASCII characters and no backslash");
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => {
            if p.is_empty() || p.len() > 5 || !p.bytes().all(|b| b.is_ascii_digit()) {
                return Err("invalid port");
            }
            (h, Some(p.parse::<u32>().ok().and_then(|n| u16::try_from(n).ok()).ok_or("invalid port")?))
        }
        None => (authority, None),
    };
    let host = host.to_ascii_lowercase();
    check_hostname(&host).map_err(|_| "URL host must be a public hostname (no IP address, no local name)")?;
    Ok(WebUrl { host, port, tail })
}

/// `https://` URL of an image or video source in a UI tree (§6.2, §6.4): ≤ 2,048 bytes, no
/// userinfo and no port.
pub(crate) fn check_media_url(s: &str) -> Result<(), &'static str> {
    let u = parse_web_url(s, MAX_WEB_URL_BYTES)?;
    if u.port.is_some() {
        return Err("media URLs must not carry a port");
    }
    Ok(())
}

/// Number of Unicode scalar values (what JSON Schema `maxLength` counts for non-surrogates).
pub fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn in_ranges(table: &[(u32, u32)], c: char) -> bool {
    let cp = c as u32;
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < cp {
                std::cmp::Ordering::Less
            } else if lo > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Is `c` a "control character" (General_Category Cc, Cf, Zl, Zp, Co, Cs or Cn)?
pub fn is_control(c: char) -> bool {
    in_ranges(&CONTROL_RANGES, c)
}

/// Is `c` a format character (General_Category Cf)?
pub fn is_format(c: char) -> bool {
    in_ranges(&FORMAT_RANGES, c)
}

/// Does `s` contain a control character ([`is_control`])?
pub fn has_control(s: &str) -> bool {
    s.chars().any(is_control)
}

/// Is every byte of `s` printable ASCII (0x20–0x7E)?
pub fn is_printable_ascii(s: &str) -> bool {
    s.bytes().all(|b| (0x20..=0x7e).contains(&b))
}

/// Human text (names, titles, labels): `min..=max` characters, no control characters, and when
/// `min > 0` at least one non-whitespace character.
///
/// Schema: `minLength`/`maxLength` plus the generated no-control character class and `\S`.
pub(crate) fn check_text(s: &str, min: usize, max: usize) -> Result<(), String> {
    let n = char_len(s);
    if n < min || n > max {
        return Err(if min == max {
            format!("must be exactly {min} characters (got {n})")
        } else {
            format!("must be {min} to {max} characters (got {n})")
        });
    }
    if has_control(s) {
        return Err("must not contain control characters (Unicode Cc, Cf, Zl, Zp, Co, Cs or Cn)".into());
    }
    if min > 0 && s.chars().all(char::is_whitespace) {
        return Err("must not be blank".into());
    }
    Ok(())
}

/// License expression: `^[A-Za-z0-9.+:() -]{1,64}$` with at least one alphanumeric character
/// (schema: also `[A-Za-z0-9]`).
pub(crate) fn is_license_expr(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b" .+:()-".contains(&b))
        && s.bytes().any(|b| b.is_ascii_alphanumeric())
}

/// Lowercase hex string of exactly `len` characters.
pub fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Non-empty, padded, standard-alphabet base64.
pub fn is_base64(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() || !b.len().is_multiple_of(4) {
        return false;
    }
    let pad = b.iter().rev().take_while(|&&c| c == b'=').count();
    pad <= 2 && b[..b.len() - pad].iter().all(|&c| c.is_ascii_alphanumeric() || c == b'+' || c == b'/')
}

/// Default_Ignorable_Code_Point (Unicode DerivedCoreProperties), as inclusive ranges.
const DEFAULT_IGNORABLE: &[(u32, u32)] = &[
    (0x00AD, 0x00AD),
    (0x034F, 0x034F),
    (0x061C, 0x061C),
    (0x115F, 0x1160),
    (0x17B4, 0x17B5),
    (0x180B, 0x180F),
    (0x200B, 0x200F),
    (0x202A, 0x202E),
    (0x2060, 0x206F),
    (0x3164, 0x3164),
    (0xFE00, 0xFE0F),
    (0xFEFF, 0xFEFF),
    (0xFFA0, 0xFFA0),
    (0xFFF0, 0xFFF8),
    (0x1BCA0, 0x1BCA3),
    (0x1D173, 0x1D17A),
    (0xE0000, 0xE0FFF),
];

fn is_default_ignorable(c: char) -> bool {
    let cp = c as u32;
    DEFAULT_IGNORABLE.iter().any(|&(lo, hi)| (lo..=hi).contains(&cp))
}

/// NFKC, then full case folding, then NFKC again, with default-ignorable code points removed
/// (Unicode's NFKC_Casefold, for the reserved-name rule of §3.2).
///
/// Case folding is Rust's full lowercase mapping plus the CaseFolding.txt entries that differ from
/// it (`ß`/`ẞ` → `ss`, `ſ` → `s`, final sigma → sigma, the Greek symbol variants); the remaining
/// differences (Cherokee, which folds to upper case) cannot produce Latin letters.
pub fn nfkc_casefold(s: &str) -> String {
    let mut folded = String::with_capacity(s.len());
    for c in s.nfkc() {
        match c {
            'ß' | 'ẞ' => folded.push_str("ss"),
            'ſ' => folded.push('s'),
            'ς' => folded.push('σ'),
            'ϐ' => folded.push('β'),
            'ϑ' => folded.push('θ'),
            'ϕ' => folded.push('φ'),
            'ϖ' => folded.push('π'),
            'ϰ' => folded.push('κ'),
            'ϱ' => folded.push('ρ'),
            'ϵ' => folded.push('ε'),
            c => folded.extend(c.to_lowercase()),
        }
    }
    folded.nfkc().filter(|c| !is_default_ignorable(*c)).collect()
}

/// The UTS #39 skeleton of `s` (NFD, each code point replaced by its confusables.txt prototype,
/// NFD again), with the confusables that can spell a reserved word (`confusable_tables.rs`).
fn skeleton(s: &str) -> String {
    use crate::confusable_tables::CONFUSABLES;
    let mut out = String::with_capacity(s.len());
    for c in s.nfd() {
        match CONFUSABLES.binary_search_by_key(&(c as u32), |e| e.0) {
            Ok(i) => out.push_str(CONFUSABLES[i].1),
            Err(_) => out.push(c),
        }
    }
    out.nfd().collect()
}

/// The form the reserved-name rule compares: skeleton, NFKC case folding, skeleton again, NFKC case
/// folding again (so look-alikes in either case count: `vaIve`, `Ѕteam`, `bаthysphere` with a
/// Cyrillic `а`), then without combining marks (`Bàthysphere`).
pub fn reserved_form(s: &str) -> String {
    let once = nfkc_casefold(&skeleton(&s.nfkc().collect::<String>()));
    let twice = nfkc_casefold(&skeleton(&once));
    twice.nfd().filter(|c| !unicode_normalization::char::is_combining_mark(*c)).collect()
}

/// Reserved plugin names and authors (§3.2): after NFKC and case folding the text contains
/// `bathysphere` or `valve`, or is exactly `steam` (surrounding whitespace ignored), or its
/// [`reserved_form`] (UTS #39 skeletons) does the same with the reserved words' forms.
pub fn is_reserved_name(name: &str) -> bool {
    let f = nfkc_casefold(name);
    if f.contains("bathysphere") || f.contains("valve") || f.trim() == "steam" {
        return true;
    }
    let r = reserved_form(name);
    r.contains(&reserved_form("bathysphere")) || r.contains(&reserved_form("valve")) || r.trim() == reserved_form("steam")
}

/// The words of an author's name for [`is_reserved_author`]: its skeleton (NFKC first) without
/// combining marks and default-ignorable code points, split at every character that is not a
/// letter or digit (each such run is a word: `ValVe`), and each run split again between letters
/// and digits and before an uppercase letter that follows a lowercase one (`ValveSoftware`,
/// `Valve2`). The skeleton comes first, so a look-alike capital (`vaIve`, `I` for `l`) does not
/// start a word.
fn author_words(s: &str) -> Vec<String> {
    let clean: String = skeleton(&s.nfkc().collect::<String>())
        .chars()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c) && !is_default_ignorable(*c))
        .collect();
    let mut out = Vec::new();
    for run in clean.split(|c: char| !c.is_alphanumeric()).filter(|r| !r.is_empty()) {
        out.push(run.to_owned());
        let mut word = String::new();
        let mut prev: Option<char> = None;
        for c in run.chars() {
            if let Some(p) = prev {
                if (p.is_lowercase() && c.is_uppercase()) || p.is_alphabetic() != c.is_alphabetic() {
                    out.push(std::mem::take(&mut word));
                }
            }
            word.push(c);
            prev = Some(c);
        }
        out.push(word);
    }
    out
}

/// Reserved `authors` entries (§3.2): after NFKC and case folding (look-alikes included, as for
/// [`is_reserved_name`]) the entry contains `bathysphere`, is exactly `steam`, or has a word
/// `valve`: a run of letters and digits, or a part of one between a letter and a digit or before
/// an uppercase letter that follows a lowercase one (`Valve Corporation`, `ValVe`,
/// `ValveSoftware`, `Valve2`). Unlike a plugin name, an author may contain `valve` inside a word,
/// as surnames do (`Valverde`, `Valvekar`).
pub fn is_reserved_author(author: &str) -> bool {
    let f = nfkc_casefold(author);
    let r = reserved_form(author);
    if f.contains("bathysphere") || f.trim() == "steam" || r.contains(&reserved_form("bathysphere")) || r.trim() == reserved_form("steam") {
        return true;
    }
    let valve = reserved_form("valve");
    author_words(author).iter().any(|w| nfkc_casefold(w) == "valve" || reserved_form(w) == valve)
}

/// Does every blank-separated word of an author's name meet the UTS #39 Highly Restrictive
/// profile ([`is_highly_restrictive`], §3.2)? A person's name may use one script per word
/// (`Иван Petrov`), but no word may mix scripts (`Аlice` with a Cyrillic `А`).
pub fn is_highly_restrictive_words(s: &str) -> bool {
    s.split_whitespace().all(is_highly_restrictive)
}

/// A code point's augmented Script_Extensions set (UTS #39 §5.1), or `None` for Common and
/// Inherited, which go with every script.
fn augmented_scripts(c: char) -> Option<Vec<u16>> {
    use crate::confusable_tables::{SCRIPTS, SCRIPT_EXTENSIONS, SCRIPT_NAMES};
    let cp = c as u32;
    let idx = |name: &str| SCRIPT_NAMES.iter().position(|n| *n == name).map(|i| i as u16);
    let mut set: Vec<u16> = match SCRIPT_EXTENSIONS.binary_search_by(|e| {
        if e.1 < cp {
            std::cmp::Ordering::Less
        } else if e.0 > cp {
            std::cmp::Ordering::Greater
        } else {
            std::cmp::Ordering::Equal
        }
    }) {
        Ok(i) => SCRIPT_EXTENSIONS[i].2.to_vec(),
        Err(_) => match SCRIPTS.binary_search_by(|e| {
            if e.1 < cp {
                std::cmp::Ordering::Less
            } else if e.0 > cp {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        }) {
            Ok(i) => vec![SCRIPTS[i].2],
            Err(_) => idx("Zzzz").into_iter().collect(),
        },
    };
    if set.iter().any(|s| Some(*s) == idx("Zyyy") || Some(*s) == idx("Zinh")) {
        return None;
    }
    // Han goes with Japanese, Korean and Bopomofo writing; kana with Japanese; Hangul with Korean.
    let has = |set: &[u16], n: &str| idx(n).is_some_and(|i| set.contains(&i));
    let (hanb, jpan, kore) = (HANB, JPAN, KORE);
    let mut extra = Vec::new();
    if has(&set, "Hani") {
        extra.extend([hanb, jpan, kore]);
    }
    if has(&set, "Hira") || has(&set, "Kana") {
        extra.push(jpan);
    }
    if has(&set, "Hang") {
        extra.push(kore);
    }
    if has(&set, "Bopo") {
        extra.push(hanb);
    }
    set.extend(extra);
    Some(set)
}

/// Pseudo-script ids for the UTS #39 augmentation (above every Script index).
const HANB: u16 = 1000;
const JPAN: u16 = 1001;
const KORE: u16 = 1002;

/// Does `s` meet the UTS #39 Highly Restrictive profile (§3.2, for `name` and `authors`): all of
/// it in one script (Common and Inherited code points go with any), or covered by Latin with Han
/// and Hiragana and Katakana, Latin with Han and Bopomofo, or Latin with Han and Hangul?
pub fn is_highly_restrictive(s: &str) -> bool {
    let sets: Vec<Vec<u16>> = s.chars().filter_map(augmented_scripts).collect();
    let Some((first, rest)) = sets.split_first() else { return true };
    if first.iter().any(|sc| rest.iter().all(|other| other.contains(sc))) {
        return true;
    }
    let latin = crate::confusable_tables::SCRIPT_NAMES.iter().position(|n| *n == "Latn").map(|i| i as u16);
    [HANB, JPAN, KORE].iter().any(|combo| sets.iter().all(|set| set.contains(combo) || latin.is_some_and(|l| set.contains(&l))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_ids() {
        for ok in ["io.github.alice.battery-notes", "a.b.c", "com.example.x-y", "0.1.2"] {
            assert!(is_plugin_id(ok), "{ok}");
        }
        for bad in ["", "a.b", "A.b.c", "a..b.c", ".a.b.c", "a.b.c.", "a-b.c.d", "a.b.c_d", "a.b.ç"] {
            assert!(!is_plugin_id(bad), "{bad}");
        }
        let long = format!("a.b.{}", "c".repeat(124));
        assert_eq!(long.len(), 128);
        assert!(is_plugin_id(&long));
        assert!(!is_plugin_id(&format!("{long}c")));
    }

    #[test]
    fn contribution_ids_and_keys() {
        assert!(is_contribution_id("main"));
        assert!(is_contribution_id("0-a"));
        assert!(is_contribution_id(&"a".repeat(48)));
        assert!(!is_contribution_id(&"a".repeat(49)));
        assert!(!is_contribution_id("-a"));
        assert!(!is_contribution_id("Main"));
        assert!(!is_contribution_id(""));
        assert!(is_setting_key("showPlaytime"));
        assert!(is_setting_key("a_1"));
        assert!(!is_setting_key("1a"));
        assert!(!is_setting_key("_a"));
        assert!(!is_setting_key("a-b"));
        assert!(is_setting_key(&"a".repeat(32)));
        assert!(!is_setting_key(&"a".repeat(33)));
    }

    #[test]
    fn hostnames() {
        for ok in ["api.example.com", "a.io", "xn--bcher-kva.example", "1password.com", "a-b.c-d.ef"] {
            assert_eq!(check_hostname(ok), Ok(()), "{ok}");
        }
        for bad in [
            "",
            "localhost",
            "foo.localhost",
            "printer.local",
            "svc.internal",
            "nas.lan",
            "box.home.arpa",
            "x.localdomain",
            "*.example.com",
            "api.example.com:443",
            "1.2.3.4",
            "API.example.com",
            "example.com.",
            "-a.example.com",
            "a-.example.com",
            "a..b",
            "[::1]",
            "::1",
            "example",
            "a.b.123",
            "a_b.example.com",
            "ex ample.com",
        ] {
            assert!(check_hostname(bad).is_err(), "{bad}");
        }
        let long_label = "a".repeat(64);
        assert!(check_hostname(&format!("{long_label}.com")).is_err());
    }

    #[test]
    fn rel_paths() {
        for ok in ["main.js", "assets/icon.png", "a/b/c.d.e", "a/b...x", "_x/-y"] {
            assert_eq!(check_rel_path(ok), Ok(()), "{ok}");
        }
        for bad in
            ["", "/main.js", "../x", "a/../b", "./a", "a/./b", "a//b", "a/", ".hidden", "a/.b", "a\\b", "a b", "ä.js", "a?.js", "a/...x"]
        {
            assert!(check_rel_path(bad).is_err(), "{bad}");
        }
        assert!(check_rel_path(&"a".repeat(256)).is_ok());
        assert!(check_rel_path(&"a".repeat(257)).is_err());
    }

    #[test]
    fn https_urls() {
        for ok in ["https://github.com/alice/x", "https://example.com", "https://example.com:8443/a?b=c#d", "https://a.b/"] {
            assert!(is_https_url(ok), "{ok}");
        }
        for bad in [
            "http://github.com",
            "https://",
            "https:///x",
            "https://a b",
            "https://ex@mple.com/",
            "https://example.com:/x",
            "https://example.com:123456/",
            "https://example.com/a b",
            "ftp://x.y",
            "https://example.com?x",
        ] {
            assert!(!is_https_url(bad), "{bad}");
        }
    }

    #[test]
    fn web_urls() {
        let u = parse_web_url("https://API.Example.com:443/x?y#z", MAX_WEB_URL_BYTES).unwrap();
        assert_eq!(u.host, "api.example.com");
        assert_eq!(u.port, Some(443));
        assert_eq!(u.tail, "/x?y#z");
        assert!(u.has_query_or_fragment());
        let u = parse_web_url("https://cdn.example.com", MAX_WEB_URL_BYTES).unwrap();
        assert_eq!((u.port, u.tail), (None, ""));
        assert!(parse_web_url("https://a.example?q", 100).unwrap().has_query_or_fragment());
        for bad in [
            "http://a.example/",
            "https://user@a.example/",
            "https://a.example\\@b.example/",
            "https://127.0.0.1/",
            "https://[::1]/",
            "https://localhost/",
            "https://a.example:99999/",
            "https://a.example:/x",
            "https://a.example/a b",
            "https://a.example/\u{e9}",
            "https://a.example/x\\y",
            "javascript:alert(1)",
            "https://",
        ] {
            assert!(parse_web_url(bad, MAX_WEB_URL_BYTES).is_err(), "{bad}");
        }
        assert!(parse_web_url(&format!("https://a.example/{}", "x".repeat(2048)), MAX_WEB_URL_BYTES).is_err());
        assert!(check_media_url("https://cdn.example.com/a.png").is_ok());
        assert!(check_media_url("https://cdn.example.com:443/a.png").is_err());
    }

    #[test]
    fn texts() {
        assert!(check_text("Battery Notes", 1, 64).is_ok());
        assert!(check_text("", 1, 64).is_err());
        assert!(check_text("   ", 1, 64).is_err());
        assert!(check_text("a\nb", 1, 64).is_err());
        assert!(check_text("a\u{7f}", 1, 64).is_err());
        assert!(check_text(&"é".repeat(64), 1, 64).is_ok());
        assert!(check_text(&"é".repeat(65), 1, 64).is_err());
        assert!(check_text("", 0, 10).is_ok());
        // Cf, Zl, Zp, Co and Cn as well as Cc.
        for bad in ["a\u{200b}", "a\u{202e}b", "a\u{2028}", "a\u{2029}", "a\u{e000}", "a\u{378}", "a\u{85}", "a\u{feff}"] {
            assert!(check_text(bad, 1, 64).is_err(), "{bad:?}");
        }
        for ok in ["Übersicht 🗒", "日本語", "a\u{a0}b", "e\u{301}"] {
            assert!(check_text(ok, 1, 64).is_ok(), "{ok:?}");
        }
    }

    #[test]
    fn control_table_is_sorted_and_matches_std_for_assigned_cc() {
        for w in CONTROL_RANGES.windows(2) {
            assert!(w[0].1 < w[1].0, "{w:?}");
        }
        for c in '\0'..='\u{ff}' {
            assert_eq!(is_control(c), c.is_control() || c == '\u{ad}', "{c:?}");
        }
        assert!(is_control('\u{10ffff}'));
        assert!(!is_control('😀'));
    }

    #[test]
    fn printable_ascii_and_hex() {
        assert!(is_printable_ascii("upower --dump ~/x"));
        assert!(!is_printable_ascii("a\tb"));
        assert!(!is_printable_ascii("é"));
        assert!(is_lower_hex("0123456789abcdef", 16));
        assert!(!is_lower_hex("0123456789ABCDEF", 16));
        assert!(!is_lower_hex("abc", 4));
        assert!(is_base64("AAAA"));
        assert!(is_base64("AA=="));
        assert!(!is_base64("AAA"));
        assert!(!is_base64(""));
        assert!(!is_base64("A==="));
    }

    #[test]
    fn licenses() {
        assert!(is_license_expr("MIT"));
        assert!(is_license_expr("GPL-2.0-or-later OR MIT"));
        assert!(is_license_expr("LicenseRef-Custom:1.0"));
        assert!(!is_license_expr(""));
        assert!(!is_license_expr("()"));
        assert!(!is_license_expr("MIT/Apache"));
    }

    #[test]
    fn reserved_names() {
        for bad in [
            "Bathysphere Tools",
            "BATHYSPHERE",
            "My Valve helper",
            "steam",
            "Steam",
            " STEAM ",
            "Ｓｔｅａｍ",
            "ｖａｌｖｅ",
            "Valve\u{fe0f}",
            "Val\u{fe0f}ve",
            "bathyſphere",
            "VALVE",
        ] {
            assert!(is_reserved_name(bad), "{bad:?}");
        }
        for ok in ["Steam Notes", "Battery Notes", "Steamy", "Bathy", "Valv", "steam deck tools"] {
            assert!(!is_reserved_name(ok), "{ok:?}");
        }
        assert_eq!(nfkc_casefold("Straße ﬁ"), "strasse fi");
        // Look-alikes (UTS #39 skeletons): Cyrillic and Greek letters, digits and capitals that
        // read as the reserved words, and accents.
        for bad in [
            "B\u{430}thysphere", // Cyrillic а
            "\u{405}team",       // Cyrillic Ѕ
            "St\u{435}am",       // Cyrillic е
            "vaIve tools",       // capital I for l
            "va1ve",             // digit one for l
            "Stearn",            // rn for m
            "B\u{E0}thysphere",  // à
            "\u{475}alve",       // Cyrillic izhitsa for v
            "Bath\u{443}sphere", // Cyrillic у for y
        ] {
            assert!(is_reserved_name(bad), "{bad:?}");
        }
        for ok in ["Steam Notes", "Valley", "Bathtub", "Seam", "Stern", "Notizen für Spiele"] {
            assert!(!is_reserved_name(ok), "{ok:?}");
        }
        assert_eq!(crate::confusable_tables::CONFUSABLES_VERSION, crate::unicode_tables::UNICODE_VERSION);
    }

    #[test]
    fn reserved_authors() {
        // Found while verifying the look-alike rule: surnames that contain `valve` are people's
        // names, not Valve's.
        for ok in [
            "Carlos Valverde",
            "Ana Valverde-Ruiz",
            "Naveen Valvekar",
            "Valvo",
            "Steam Notes Team",
            "Alice Example",
            "\u{418}\u{432}\u{430}\u{43d} Petrov",
        ] {
            assert!(!is_reserved_author(ok), "{ok:?}");
        }
        for bad in [
            "Valve",
            "VALVE",
            "ValVe",
            "Valve Corporation",
            "Valve Software",
            "ValveSoftware",
            "Valve2",
            "Gabe @ Valve",
            "Ana Valve-Ruiz",
            "vaIve",         // capital I for l
            "VaIveCorp",     // ... in a camel-case word
            "Va1ve",         // digit one for l
            "V\u{E0}lve",    // à
            "Val\u{fe0f}ve", // a variation selector
            "\u{475}alve",   // Cyrillic izhitsa for v
            "steam",
            " Steam ",
            "\u{405}team", // Cyrillic Ѕ
            "Bathysphere Team",
            "TheBathysphereTeam",
            "B\u{430}thysphere", // Cyrillic а
        ] {
            assert!(is_reserved_author(bad), "{bad:?}");
        }
    }

    #[test]
    fn highly_restrictive_words() {
        // One script per word: people's names may combine words in different scripts.
        for ok in
            ["\u{418}\u{432}\u{430}\u{43d} Petrov", "Mohammed \u{639}\u{644}\u{64a}", "Alice & \u{411}\u{43e}\u{431}", "山田 太郎", "Alice"]
        {
            assert!(is_highly_restrictive_words(ok), "{ok:?}");
        }
        assert!(!is_highly_restrictive("\u{418}\u{432}\u{430}\u{43d} Petrov"), "the whole entry mixes scripts");
        for bad in ["\u{410}lice", "Al\u{456}ce Example", "Feather\u{432}olf"] {
            assert!(!is_highly_restrictive_words(bad), "{bad:?}");
        }
    }

    #[test]
    fn highly_restrictive() {
        for ok in [
            "Battery Notes",
            "Notizen für Spiele ☕",
            "Заметки",
            "笔记 Notes",
            "ノート Notes 日本",
            "메모 Notes 漢字",
            "注音ㄅㄆ Notes",
            "Alice Example",
            "",
            "123 – 456",
            "Ελληνικά",
        ] {
            assert!(is_highly_restrictive(ok), "{ok:?}");
        }
        for bad in ["B\u{430}ttery", "Notes заметки", "Alpha βeta", "ノート 메모", "Notes \u{5D0}"] {
            assert!(!is_highly_restrictive(bad), "{bad:?}");
        }
    }
}
