// SPDX-License-Identifier: GPL-2.0-or-later
//! The privacy pass, with kit v0's rules (`bathys-probe.sh` `REDACT_AWK`), over every file the
//! archive holds.
//!
//! Personal words are read only into memory and never written: the user name, the host name,
//! and from Steam's `loginusers.vdf` the persona and account names, the SteamID64s and their
//! account ids, the `userdata/<n>` folder names, and `AutoLoginUser` from `registry.vdf`. Then,
//! in this order: the home folder in paths becomes `~` (also the folder HOME links to,
//! `/home/<user>` and `/var/home/<user>`, longest first), `USER=`/`LOGNAME=`/`@<user>.` become `<user>`, SteamID64s `[steamid]`,
//! `userdata/<digits>` `userdata/<account>`, MAC addresses `[mac]`, UUIDs `[uuid]`, e-mail
//! addresses `[email]`, IPv4 addresses other than 127.0.0.1 and 0.0.0.0 `[ip]`, IPv6 addresses
//! `[ip]`, runs of 32+ hex digits `[hex]`, and each personal word (whole word, any case, also in
//! the forms the report writes non-ASCII letters) `[persona]`, `[host]`, `[steam-account]`,
//! `[user]`, `[steamid]` or `[account]`. Words that are never personal even when they are also a
//! user name (`deck`, `steam` …) and every word of the doctor's own source are left alone, as kit
//! v0 leaves its own words. JSON keys are kept; only values change.
//!
//! A dotted four-part number is a version, not an address, by §10.1's rule
//! ([`bathys_proto::doctor::dotted_quad_is_version`], which the privacy check applies): in
//! JSON when its key is one of [`VERSION_KEYS`] or it is a member of `device.packages`; in text
//! when the line's label (the words before its first `:`) ends in one of those words (`gamescope
//! version: 3.16.30.2`). A number in 10/8, 100.64/10, 169.254/16, 172.16/12 or 192.168/16 is
//! always an address.

use std::collections::{BTreeMap, BTreeSet};

use bathys_proto::doctor::{is_private_ipv4, PACKAGES_PATH, VERSION_KEYS};
use serde_json::Value;

use crate::env::Env;
use crate::fsx::read_small;

const COMMON: &[&str] = &[
    "deck",
    "steam",
    "steamdeck",
    "steamos",
    "valve",
    "user",
    "root",
    "admin",
    "home",
    "gamer",
    "player",
    "linux",
    "arch",
    "bazzite",
    "cachyos",
    "holo",
];

/// Words of the doctor's own source (never personal).
const SELF_SOURCES: &[&str] = &[
    include_str!("facts/mod.rs"),
    include_str!("facts/host.rs"),
    include_str!("facts/stack.rs"),
    include_str!("facts/steam.rs"),
    include_str!("facts/power.rs"),
    include_str!("results.rs"),
    include_str!("binaries.rs"),
    include_str!("../checklist.json"),
];

/// The redaction pass.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    homes: Vec<String>,
    users: Vec<String>,
    deny: Vec<(String, String)>,
    /// Personal words skipped because they are common words (counted only).
    skipped: u64,
    /// Replacements per category.
    pub counts: BTreeMap<String, u64>,
}

fn mangle_chars(w: &str) -> String {
    w.chars().map(|c| if (' '..='~').contains(&c) { c } else { '?' }).collect()
}

fn mangle_bytes(w: &str) -> String {
    w.bytes().map(|b| if (0x20..=0x7e).contains(&b) { b as char } else { '?' }).collect()
}

fn jesc(w: &str) -> String {
    w.replace('\\', "\\\\").replace('"', "\\\"")
}

fn forms(w: &str) -> Vec<String> {
    let mut v = vec![w.to_owned(), mangle_chars(w), mangle_bytes(w), jesc(&mangle_chars(w)), jesc(&mangle_bytes(w))];
    v.sort();
    v.dedup();
    // Longest first, so a longer form is replaced before a shorter one inside it.
    v.sort_by_key(|s| std::cmp::Reverse(s.len()));
    v
}

fn vocabulary() -> BTreeSet<String> {
    let mut voc: BTreeSet<String> = COMMON.iter().map(|s| (*s).to_owned()).collect();
    for src in SELF_SOURCES {
        let lower = src.to_ascii_lowercase();
        for w in lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')) {
            if w.len() >= 3 {
                voc.insert(w.to_owned());
            }
        }
    }
    voc
}

/// `"Key"  "value"` from a KeyValues text line (escapes `\"` and `\\` undone).
fn kv_line(line: &str, key: &str) -> Option<String> {
    let l = line.trim();
    let rest = l.strip_prefix(&format!("\"{key}\""))?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => out.push(chars.next()?),
            '"' => return Some(out),
            c => out.push(c),
        }
    }
    None
}

impl Redactor {
    /// Build the deny list for `env` (reads `loginusers.vdf`, `registry.vdf`, the host name and
    /// the `userdata` folder names into memory).
    pub fn for_env(env: &Env) -> Redactor {
        let mut r = Redactor::default();
        let voc = vocabulary();
        let add = |tag: &str, w: &str, r: &mut Redactor| {
            let w = w.trim();
            if w.is_empty() || w.contains('\n') || w.contains('\t') {
                return;
            }
            let numeric = w.bytes().all(|b| b.is_ascii_digit());
            if (numeric && w.len() < 5) || (!numeric && w.chars().count() < 3) {
                return;
            }
            if voc.contains(&w.to_lowercase()) {
                r.skipped += 1;
                return;
            }
            for f in forms(w) {
                if !r.deny.iter().any(|(_, d)| d.eq_ignore_ascii_case(&f)) {
                    r.deny.push((tag.to_owned(), f));
                }
            }
        };
        add("user", &env.user, &mut r);
        let host = crate::fsx::first_line(&env.p("/proc/sys/kernel/hostname"))
            .or_else(|| crate::fsx::first_line(&env.p("/etc/hostname")));
        if let Some(h) = host {
            let lower = h.to_lowercase();
            let common = [
                "steamdeck",
                "localhost",
                "localhost.localdomain",
                "cachyos",
                "cachyos-handheld",
                "bazzite",
                "archlinux",
                "fedora",
                "ubuntu",
                "debian",
                "steamos",
                "(none)",
            ];
            if !common.contains(&lower.as_str()) {
                add("host", &h, &mut r);
                if let Some(short) = h.split('.').next() {
                    add("host", short, &mut r);
                }
            }
        }
        for rel in [
            ".local/share/Steam",
            ".steam/steam",
            ".steam/root",
            ".var/app/com.valvesoftware.Steam/data/Steam",
            ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        ] {
            let root = env.h(rel);
            if let Some(t) = read_small(&root.join("config/loginusers.vdf"), 4 << 20) {
                for l in t.lines() {
                    if let Some(p) = kv_line(l, "PersonaName") {
                        add("persona", &p, &mut r);
                    }
                    if let Some(a) = kv_line(l, "AccountName") {
                        add("steam-account", &a, &mut r);
                    }
                    let t = l.trim().trim_matches('"');
                    if t.len() == 17 && t.starts_with("7656119") && t.bytes().all(|b| b.is_ascii_digit()) {
                        add("steamid", t, &mut r);
                        if let Ok(n) = t.parse::<u64>() {
                            add("account", &(n - 76_561_197_960_265_728).to_string(), &mut r);
                        }
                    }
                }
            }
            for d in crate::fsx::list_dir(&root.join("userdata")) {
                if d.bytes().all(|b| b.is_ascii_digit()) && root.join("userdata").join(&d).is_dir() {
                    add("account", &d, &mut r);
                }
            }
        }
        for rel in [".steam/registry.vdf", ".var/app/com.valvesoftware.Steam/.steam/registry.vdf"] {
            if let Some(t) = read_small(&env.h(rel), 4 << 20) {
                for l in t.lines() {
                    if let Some(a) = kv_line(l, "AutoLoginUser") {
                        add("steam-account", &a, &mut r);
                    }
                }
            }
        }
        // Home folder prefixes (longest first) and the user name, in every form.
        let mut homes = Vec::new();
        if !env.user.is_empty() {
            homes.extend(forms(&format!("/var/home/{}", env.user)));
        }
        let h = env.home.to_string_lossy().into_owned();
        if !h.is_empty() && h != "/" {
            homes.extend(forms(&h));
            // HOME reached through a link: paths through its target are the home folder too.
            if let Ok(real) = std::fs::canonicalize(env.p(&env.home)) {
                let real = env.logical(&real).to_string_lossy().into_owned();
                if real != h && real != "/" {
                    homes.extend(forms(&real));
                }
            }
        }
        if !env.user.is_empty() {
            homes.extend(forms(&format!("/home/{}", env.user)));
        }
        // Longest first, so a prefix never cuts a longer one (`/var/home/<user>` before
        // `/home/<user>`).
        homes.sort_by_key(|p| std::cmp::Reverse(p.len()));
        homes.dedup();
        r.homes = homes;
        if !env.user.is_empty() {
            r.users = forms(&env.user);
        }
        // Longest words first.
        r.deny.sort_by_key(|(_, w)| std::cmp::Reverse(w.len()));
        r
    }

    /// A redactor with only the pattern rules (and these personal words), for tests.
    pub fn with_words(words: &[(&str, &str)]) -> Redactor {
        let mut r = Redactor::default();
        for (t, w) in words {
            for f in forms(w) {
                r.deny.push(((*t).to_owned(), f));
            }
        }
        r.deny.sort_by_key(|(_, w)| std::cmp::Reverse(w.len()));
        r
    }

    fn bump(&mut self, tag: &str) {
        *self.counts.entry(tag.to_owned()).or_default() += 1;
    }

    /// Redact one line of text. `versionish`: the line is the value of a version key (§10.1), so
    /// its dotted four-part numbers outside the private ranges are versions.
    pub fn line(&mut self, s: &str, versionish: bool) -> String {
        let mut s = s.to_owned();
        for h in self.homes.clone() {
            s = self.lit(&s, &h, "~", "home");
        }
        for u in self.users.clone() {
            s = self.lit(&s, &format!("USER={u}"), "USER=<user>", "user");
            s = self.lit(&s, &format!("LOGNAME={u}"), "LOGNAME=<user>", "user");
            s = self.lit_any(&s, &format!("@{u}."), "@<user>.", "user");
        }
        s = self.steamid(&s);
        s = self.userdata(&s);
        s = self.mac(&s);
        s = self.uuid(&s);
        s = self.email(&s);
        s = self.ipv4(&s, versionish);
        s = self.ipv6(&s);
        s = self.hex32(&s);
        for (tag, w) in self.deny.clone() {
            s = self.word(&s, &w, &tag);
        }
        s
    }

    /// Redact a text file line by line. A line whose label ([`text_label_is_version`]) names a
    /// version keeps its dotted versions.
    pub fn text(&mut self, t: &str) -> String {
        let mut out = String::with_capacity(t.len());
        for (i, l) in t.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            let versionish = l.split_once(':').is_some_and(|(label, _)| text_label_is_version(label));
            out.push_str(&self.line(l, versionish));
        }
        out
    }

    /// Redact every string value of a JSON document (keys kept). A string directly under a
    /// version key, or a member of `device.packages`, keeps its dotted versions (§10.1, the rule
    /// [`bathys_proto::doctor::privacy_issues`] checks).
    pub fn json(&mut self, v: &mut Value) {
        self.walk(v, "$", None);
    }

    fn walk(&mut self, v: &mut Value, at: &str, parent_key: Option<(&str, &str)>) {
        match v {
            Value::String(s) => {
                let versionish = parent_key.is_some_and(|(parent, key)| version_place(parent, key));
                let r = self.line(s, versionish);
                *s = r;
            }
            Value::Array(a) => {
                for (i, x) in a.iter_mut().enumerate() {
                    self.walk(x, &format!("{at}[{i}]"), None);
                }
            }
            Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    let here = format!("{at}.{k}");
                    self.walk(x, &here, Some((at, k.as_str())));
                }
            }
            _ => {}
        }
    }

    /// Category counts plus the common-word skips.
    pub fn summary(&self) -> BTreeMap<String, u64> {
        let mut c = self.counts.clone();
        if self.skipped > 0 {
            c.insert("common-word-not-redacted".into(), self.skipped);
        }
        c
    }

    fn lit(&mut self, s: &str, w: &str, rep: &str, tag: &str) -> String {
        // Replace `w` unless followed by a name character.
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find(w) {
            let after = rest[i + w.len()..].chars().next();
            if after.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-') {
                out.push_str(&rest[..i + w.len()]);
            } else {
                out.push_str(&rest[..i]);
                out.push_str(rep);
                self.bump(tag);
            }
            rest = &rest[i + w.len()..];
        }
        out.push_str(rest);
        out
    }

    fn lit_any(&mut self, s: &str, w: &str, rep: &str, tag: &str) -> String {
        let n = s.matches(w).count() as u64;
        if n > 0 {
            *self.counts.entry(tag.to_owned()).or_default() += n;
        }
        s.replace(w, rep)
    }

    fn word(&mut self, s: &str, w: &str, tag: &str) -> String {
        let lw = w.to_lowercase();
        let ls = s.to_lowercase();
        if lw.is_empty() || ls.len() != s.len() || !ls.contains(&lw) {
            if ls.len() != s.len() {
                // Case mapping changed the length (rare non-ASCII); match exactly instead.
                return self.word_exact(s, w, tag);
            }
            return s.to_owned();
        }
        let mut out = String::new();
        let mut i = 0;
        let b = s.as_bytes();
        while let Some(off) = ls[i..].find(&lw) {
            let at = i + off;
            let end = at + lw.len();
            let before = if at > 0 { b[at - 1] } else { 0 };
            let after = b.get(end).copied().unwrap_or(0);
            if before.is_ascii_alphanumeric()
                || after.is_ascii_alphanumeric()
                || !s.is_char_boundary(at)
                || !s.is_char_boundary(end)
            {
                let next = at + ls[at..].chars().next().map_or(1, char::len_utf8);
                out.push_str(&s[i..next]);
                i = next;
                continue;
            }
            out.push_str(&s[i..at]);
            out.push('[');
            out.push_str(tag);
            out.push(']');
            self.bump(tag);
            i = end;
        }
        out.push_str(&s[i..]);
        out
    }

    fn word_exact(&mut self, s: &str, w: &str, tag: &str) -> String {
        let n = s.matches(w).count() as u64;
        if n == 0 {
            return s.to_owned();
        }
        *self.counts.entry(tag.to_owned()).or_default() += n;
        s.replace(w, &format!("[{tag}]"))
    }

    fn scan(&mut self, s: &str, tag: &str, rep: &str, find: impl Fn(&[u8], usize) -> Option<usize>) -> String {
        let b = s.as_bytes();
        let mut out = String::new();
        let mut i = 0;
        let mut last = 0;
        while i < b.len() {
            if s.is_char_boundary(i) {
                if let Some(len) = find(b, i) {
                    if s.is_char_boundary(i + len) {
                        out.push_str(&s[last..i]);
                        out.push_str(rep);
                        self.bump(tag);
                        i += len;
                        last = i;
                        continue;
                    }
                }
            }
            i += 1;
        }
        out.push_str(&s[last..]);
        out
    }

    fn steamid(&mut self, s: &str) -> String {
        self.scan(s, "steamid", "[steamid]", |b, i| {
            (b.len() >= i + 17 && b[i..].starts_with(b"7656119") && b[i..i + 17].iter().all(u8::is_ascii_digit))
                .then_some(17)
        })
    }

    fn userdata(&mut self, s: &str) -> String {
        self.scan(s, "account", "userdata/<account>", |b, i| {
            if !b[i..].starts_with(b"userdata/") {
                return None;
            }
            let n = b[i + 9..].iter().take_while(|c| c.is_ascii_digit()).count();
            (n > 0).then_some(9 + n)
        })
    }

    fn mac(&mut self, s: &str) -> String {
        self.scan(s, "mac", "[mac]", |b, i| {
            if b.len() < i + 17 {
                return None;
            }
            let w = &b[i..i + 17];
            let sep = w[2];
            ((sep == b':' || sep == b'-')
                && (0..17).all(|k| if k % 3 == 2 { w[k] == sep } else { w[k].is_ascii_hexdigit() }))
            .then_some(17)
        })
    }

    fn uuid(&mut self, s: &str) -> String {
        self.scan(s, "uuid", "[uuid]", |b, i| {
            if b.len() < i + 36 {
                return None;
            }
            let w = &b[i..i + 36];
            (0..36)
                .all(|k| if [8, 13, 18, 23].contains(&k) { w[k] == b'-' } else { w[k].is_ascii_hexdigit() })
                .then_some(36)
        })
    }

    fn email(&mut self, s: &str) -> String {
        // local@domain.tld with kit v0's character classes.
        self.scan(s, "email", "[email]", |b, i| {
            let local = |c: u8| c.is_ascii_alphanumeric() || b"._%+-".contains(&c);
            if i > 0 && local(b[i - 1]) {
                return None;
            }
            let l = b[i..].iter().take_while(|c| local(**c)).count();
            if l == 0 || b.get(i + l) != Some(&b'@') {
                return None;
            }
            let d0 = i + l + 1;
            if !b.get(d0).is_some_and(u8::is_ascii_alphabetic) {
                return None;
            }
            let d = b[d0..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == b'-' || **c == b'.').count();
            let dom = &b[d0..d0 + d];
            let last_dot = dom.iter().rposition(|c| *c == b'.')?;
            let tld = &dom[last_dot + 1..];
            if tld.len() < 2 || !tld.iter().all(u8::is_ascii_alphabetic) {
                // Trim a trailing dot or a short tail.
                return None;
            }
            Some(l + 1 + d)
        })
    }

    /// A dotted quad the way [`bathys_proto::doctor::privacy_issues`] reads one: a run of digits
    /// and dots with the dots at its ends left off (`at 10.0.0.2.` and `host.10.0.0.5` hold
    /// one), with exactly four parts of 1 to 3 digits, each at most 255.
    fn ipv4(&mut self, s: &str, versionish: bool) -> String {
        self.scan(s, "ip", "[ip]", |b, i| {
            if !b[i].is_ascii_digit() {
                return None;
            }
            // Only dots may stand between the start of the run and here.
            let mut k = i;
            while k > 0 && b[k - 1] == b'.' {
                k -= 1;
            }
            if k > 0 && b[k - 1].is_ascii_digit() {
                return None;
            }
            let mut end = i;
            while end < b.len() && (b[end].is_ascii_digit() || b[end] == b'.') {
                end += 1;
            }
            while b[end - 1] == b'.' {
                end -= 1;
            }
            let core = std::str::from_utf8(&b[i..end]).ok()?;
            let parts: Vec<&str> = core.split('.').collect();
            if parts.len() != 4 || parts.iter().any(|p| p.is_empty() || p.len() > 3) {
                return None;
            }
            let nums: Vec<u16> = parts.iter().map(|p| p.parse::<u16>().ok()).collect::<Option<_>>()?;
            if nums.iter().any(|n| *n > 255) || core == "127.0.0.1" || core == "0.0.0.0" {
                return None;
            }
            let quad = [nums[0] as u8, nums[1] as u8, nums[2] as u8, nums[3] as u8];
            if versionish && !is_private_ipv4(quad) {
                return None;
            }
            Some(end - i)
        })
    }

    fn ipv6(&mut self, s: &str) -> String {
        self.scan(s, "ip", "[ip]", |b, i| {
            if i > 0 && (b[i - 1].is_ascii_hexdigit() || b[i - 1] == b':') {
                return None;
            }
            let n = b[i..].iter().take_while(|c| c.is_ascii_hexdigit() || **c == b':').count();
            let cand = std::str::from_utf8(&b[i..i + n]).ok()?;
            let groups: Vec<&str> = cand.split(':').collect();
            let full = groups.len() == 8 && groups.iter().all(|g| !g.is_empty() && g.len() <= 4);
            let compressed = cand.contains("::")
                && cand.matches("::").count() == 1
                && groups.iter().filter(|g| !g.is_empty()).count() >= 2
                && groups.iter().all(|g| g.len() <= 4);
            // `::1` style loopback and lone `::` are not personal.
            ((full || compressed) && cand != "::1" && cand != "::").then_some(n)
        })
    }

    fn hex32(&mut self, s: &str) -> String {
        self.scan(s, "hex", "[hex]", |b, i| {
            if i > 0 && b[i - 1].is_ascii_alphanumeric() {
                return None;
            }
            let n = b[i..].iter().take_while(|c| c.is_ascii_hexdigit()).count();
            (n >= 32 && !b.get(i + n).is_some_and(u8::is_ascii_alphanumeric)).then_some(n)
        })
    }
}

/// Is a string under `key` of the object at `parent` (`$.device.packages`) a place where dotted
/// four-part numbers are versions (§10.1)? A number there outside the private ranges is a version:
/// this and [`is_private_ipv4`] together are [`bathys_proto::doctor::dotted_quad_is_version`].
pub fn version_place(parent: &str, key: &str) -> bool {
    VERSION_KEYS.contains(&key) || parent == PACKAGES_PATH
}

/// Does a text line's label (the words before its first `:`) name a version (§10.1)? It does when
/// its last word is one of [`VERSION_KEYS`], compared without case: `gamescope version`,
/// `Kernel`, `Installed (package version)`.
pub fn text_label_is_version(label: &str) -> bool {
    let last = label.split(|c: char| c.is_whitespace() || "()[]".contains(c)).rfind(|w| !w.is_empty());
    last.is_some_and(|w| VERSION_KEYS.iter().any(|k| k.eq_ignore_ascii_case(w)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        let mut r = Redactor::with_words(&[("persona", "ZorblaxTheGreat"), ("host", "zorblax-deck")]);
        let s = r.line("ZorblaxTheGreat aa:bb:cc:dd:ee:ff 76561198012345678 zorblax-deck 192.168.1.23 fe80::1ff:fe23:4567:890a 127.0.0.1 x@example.com userdata/52079950/config 123e4567-e89b-12d3-a456-426614174000", false);
        assert_eq!(s, "[persona] [mac] [steamid] [host] [ip] [ip] 127.0.0.1 [email] userdata/<account>/config [uuid]");
        assert_eq!(r.line("gamescope 3.16.30.2", true), "gamescope 3.16.30.2");
        assert_eq!(r.line("1.0.0.85", true), "1.0.0.85");
        assert_eq!(
            r.line("10.0.0.85 and 100.64.1.2 and 169.254.10.20 and 172.20.0.1 and 192.168.50.7", true),
            "[ip] and [ip] and [ip] and [ip] and [ip]",
            "the private ranges are addresses even where a version may stand"
        );
        assert_eq!(r.line("172.32.0.1 and 100.128.0.1", true), "172.32.0.1 and 100.128.0.1", "just outside them");
        assert_eq!(
            r.line("package version 1.0.0.85-1", false),
            "package version [ip]-1",
            "the word version in a value does not make it a version"
        );
        assert_eq!(r.line("Zorblaxthegreat's theme", false), "[persona]'s theme");
        assert_eq!(r.line("xZorblaxTheGreat", false), "xZorblaxTheGreat", "only whole words");
        assert_eq!(r.line("1.2.3.4.5", false), "1.2.3.4.5", "not an address");
        assert_eq!(r.line(&"ab".repeat(20), false), "[hex]");
    }

    #[test]
    fn json_follows_the_proto_rule() {
        let mut r = Redactor::with_words(&[]);
        let mut v = serde_json::json!({
            "gamescope": {"version": "3.16.30.2", "packageVersion": "3.16.30.2-2", "versionNote": "1.2.3.4"},
            "device": {"packages": {"steam": "1.0.0.85-1", "lan": "192.168.0.9"}, "kernel": "6.1.2.3", "kernelHost": "172.16.4.4"},
            "packages": {"steam": "1.0.0.85-1"},
            "os": {"versionId": "3.7.13.1", "buildId": "20250521.1.2.3"},
            "steam": {"clientBuild": "1.2.3.4"},
            "list": {"version": ["1.2.3.4"]},
            "version": "192.168.1.20",
            "note": "at 10.0.0.2",
        });
        r.json(&mut v);
        assert_eq!(v["gamescope"]["version"], "3.16.30.2");
        assert_eq!(v["gamescope"]["packageVersion"], "[ip]-2", "only the keys of the list");
        assert_eq!(v["gamescope"]["versionNote"], "[ip]");
        assert_eq!(v["device"]["packages"]["steam"], "1.0.0.85-1");
        assert_eq!(v["device"]["packages"]["lan"], "[ip]");
        assert_eq!(v["device"]["kernel"], "6.1.2.3");
        assert_eq!(v["device"]["kernelHost"], "[ip]");
        assert_eq!(v["packages"]["steam"], "[ip]-1", "only device.packages");
        assert_eq!(v["os"]["versionId"], "3.7.13.1");
        assert_eq!(v["os"]["buildId"], "20250521.1.2.3");
        assert_eq!(v["steam"]["clientBuild"], "1.2.3.4");
        assert_eq!(v["list"]["version"][0], "[ip]", "an array under a version key is not a version");
        assert_eq!(v["version"], "[ip]");
        assert_eq!(v["note"], "at [ip]");
        // What the redaction left is exactly what the privacy check accepts.
        assert_eq!(bathys_proto::doctor::privacy_issues(&v, false), Vec::<String>::new());
        // The rule is proto's: the place, then the private ranges.
        for (parent, key) in
            [("$", "version"), ("$.device.packages", "x"), ("$.a", "gamescopeVersion"), ("$", "kernel")]
        {
            for ip in [[3, 16, 30, 2], [10, 0, 0, 7], [192, 168, 0, 9], [1, 0, 0, 85], [172, 31, 0, 1]] {
                assert_eq!(
                    version_place(parent, key) && !is_private_ipv4(ip),
                    bathys_proto::doctor::dotted_quad_is_version(parent, key, ip),
                    "{parent} {key} {ip:?}"
                );
            }
        }
    }

    #[test]
    fn text_labels() {
        let mut r = Redactor::with_words(&[]);
        let t = r.text("gamescope version: 3.16.30.2 (from package)\nKernel: 6.1.2.3\nInstalled (package version): 1.0.0.85-1\nPackage versions: steam 1.0.0.85-1\nnote: version 8.8.4.4\ngamescope version: 192.168.1.4\nno label 3.16.30.2 version");
        assert_eq!(
            t,
            "gamescope version: 3.16.30.2 (from package)\nKernel: 6.1.2.3\nInstalled (package version): 1.0.0.85-1\nPackage versions: steam [ip]-1\nnote: version [ip]\ngamescope version: [ip]\nno label [ip] version"
        );
        assert!(text_label_is_version("  gamescope version") && !text_label_is_version("Client build "));
        assert!(text_label_is_version("clientBuild") && text_label_is_version("KERNEL") && !text_label_is_version(""));
    }

    #[test]
    fn non_ascii_forms() {
        let mut r = Redactor::with_words(&[("persona", "Z\u{f6}rblax \u{dc}nicode")]);
        assert_eq!(r.line("by Z\u{f6}rblax \u{dc}nicode!", false), "by [persona]!");
        assert_eq!(r.line("by Z?rblax ?nicode!", false), "by [persona]!");
        assert_eq!(r.line("by Z??rblax ??nicode!", false), "by [persona]!");
    }

    #[test]
    fn addresses_next_to_dots_are_tokens_as_proto_reads_them() {
        // bathys-proto reads a dotted quad as a run of digits and dots with the dots at its ends
        // trimmed, so an address at the end of a sentence, or after a dot, is an address there.
        let mut r = Redactor::with_words(&[]);
        assert_eq!(r.line("seen at 192.168.1.20.", false), "seen at [ip].");
        assert_eq!(r.line("seen at 8.8.4.4... then", false), "seen at [ip]... then");
        assert_eq!(r.line("host.10.0.0.5 and ..10.0.0.6", false), "host.[ip] and ..[ip]");
        assert_eq!(r.line("127.000.0.1 is not 127.0.0.1", false), "[ip] is not 127.0.0.1");
        assert_eq!(r.line("gamescope 3.16.30.2.", true), "gamescope 3.16.30.2.", "a version stays");
        assert_eq!(r.line("at 10.1.2.3.", true), "at [ip].", "a private one never");
        // Still not addresses: more than four parts, or digits beyond the dots.
        for keep in ["1.2.3.4.5", "1.2.3.4..5", "1.1.2.3.4", "v1.2.3.4.5.", "6.1.2.3.4-x"] {
            assert_eq!(r.line(keep, false), keep);
        }
        let mut v =
            serde_json::json!({"note": "connected to 192.168.1.20.", "seen": ".8.8.4.4", "version": "3.16.30.2."});
        r.json(&mut v);
        assert_eq!(v, serde_json::json!({"note": "connected to [ip].", "seen": ".[ip]", "version": "3.16.30.2."}));
        assert_eq!(bathys_proto::doctor::privacy_issues(&v, false), Vec::<String>::new());
        let t = r.text("gateway: 8.8.4.4.\nKernel: 6.1.2.3.\n");
        assert_eq!(t, "gateway: [ip].\nKernel: 6.1.2.3.\n");
    }

    #[test]
    fn the_resolved_home_is_the_home_too() {
        // HOME reached through a link whose target the user name does not give (a home moved to
        // another folder and linked back): paths through the target are the home folder as well,
        // or the privacy check finds `/home/<name>` and no report is written.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("home/deck/.local/share/Steam")).unwrap();
        std::fs::create_dir_all(root.join("data/home")).unwrap();
        std::os::unix::fs::symlink("../../home/deck", root.join("data/home/mine")).unwrap();
        let env =
            Env::fake(root, "/data/home/mine", "ubuntu", 1000, std::sync::Arc::new(crate::env::ScriptedRunner::new()));
        let mut r = Redactor::for_env(&env);
        assert_eq!(
            r.line("/data/home/mine/.steam and /home/deck/.local/share/Steam", false),
            "~/.steam and ~/.local/share/Steam"
        );
        let mut v = serde_json::json!({"linkTarget": "/home/deck/.local/share/Steam"});
        r.json(&mut v);
        assert_eq!(bathys_proto::doctor::privacy_issues(&v, false), Vec::<String>::new(), "{v}");
        // The longer prefix goes first: /var/home/<user> is not cut at /home/<user>.
        let env = Env::fake(root, "/home/deck", "deck", 1000, std::sync::Arc::new(crate::env::ScriptedRunner::new()));
        let mut r = Redactor::for_env(&env);
        assert_eq!(r.line("/var/home/deck/x /home/deck/y", false), "~/x ~/y");
    }

    #[test]
    fn nothing_redacted_is_an_address_to_proto() {
        // Strings of digits, dots and a few separators: after the redaction, the privacy check
        // finds no address, under a version key or not.
        let mut r = Redactor::with_words(&[]);
        let alphabet = b"0123456789.....1.2.25 :-ax";
        let mut seed = 0x2545_f491_u32;
        for _ in 0..30_000 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let len = 4 + (seed % 22) as usize;
            let s: String = (0..len)
                .map(|k| {
                    let x = seed.rotate_left(k as u32 * 5).wrapping_mul(2_654_435_761);
                    alphabet[(x >> 7) as usize % alphabet.len()] as char
                })
                .collect();
            let mut v = serde_json::json!({"note": s, "version": s, "device": {"packages": {"p": s}}});
            r.json(&mut v);
            let found: Vec<String> = bathys_proto::doctor::privacy_issues(&v, false)
                .into_iter()
                .filter(|p| p.contains("IP address"))
                .collect();
            assert!(found.is_empty(), "{s:?} -> {v} : {found:?}");
        }
    }

    #[test]
    fn kv() {
        assert_eq!(kv_line("\t\t\"PersonaName\"\t\t\"A \\\"q\\\" b\"", "PersonaName").as_deref(), Some("A \"q\" b"));
        assert_eq!(kv_line("\"AccountName\" \"x\"", "PersonaName"), None);
    }
}
