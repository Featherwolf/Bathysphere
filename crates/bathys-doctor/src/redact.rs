// SPDX-License-Identifier: GPL-2.0-or-later
//! The privacy pass, with kit v0's rules (`bathys-probe.sh` `REDACT_AWK`), over every file the
//! archive holds.
//!
//! Personal words are read only into memory and never written: the user name, the host name,
//! and from Steam's `loginusers.vdf` the persona and account names, the SteamID64s and their
//! account ids, the `userdata/<n>` folder names, and `AutoLoginUser` from `registry.vdf`. Then,
//! in this order: the home folder in paths becomes `~` (also `/home/<user>` and
//! `/var/home/<user>`), `USER=`/`LOGNAME=`/`@<user>.` become `<user>`, SteamID64s `[steamid]`,
//! `userdata/<digits>` `userdata/<account>`, MAC addresses `[mac]`, UUIDs `[uuid]`, e-mail
//! addresses `[email]`, IPv4 addresses other than 127.0.0.1 and 0.0.0.0 `[ip]` (not in a line
//! or field about a version: `3.16.30.2` is gamescope's), IPv6 addresses `[ip]`, runs of 32+
//! hex digits `[hex]`, and each personal word (whole word, any case, also in the forms the
//! report writes non-ASCII letters) `[persona]`, `[host]`, `[steam-account]`, `[user]`,
//! `[steamid]` or `[account]`. Words that are never personal even when they are also a user
//! name (`deck`, `steam` …) and every word of the doctor's own source are left alone, as kit v0
//! leaves its own words. JSON keys are kept; only values change.

use std::collections::{BTreeMap, BTreeSet};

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
        }
        if !env.user.is_empty() {
            homes.extend(forms(&format!("/home/{}", env.user)));
        }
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

    /// Redact one line of text. `versionish` turns off the IPv4 rule (a line about versions).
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
        // Kit v0 leaves dotted numbers alone in text about versions (`3.16.30.2` is gamescope's),
        // but no version starts with 192.168 or 169.254: those LAN and link-local addresses go
        // even there.
        let lan_only = versionish || s.to_ascii_lowercase().contains("version");
        s = self.ipv4(&s, lan_only);
        s = self.ipv6(&s);
        s = self.hex32(&s);
        for (tag, w) in self.deny.clone() {
            s = self.word(&s, &w, &tag);
        }
        s
    }

    /// Redact a text file line by line.
    pub fn text(&mut self, t: &str) -> String {
        let mut out = String::with_capacity(t.len());
        for (i, l) in t.split('\n').enumerate() {
            if i > 0 {
                out.push('\n');
            }
            out.push_str(&self.line(l, false));
        }
        out
    }

    /// Redact every string value of a JSON document (keys kept). A value under a key that names
    /// a version, or in `packages`, keeps its dotted numbers.
    pub fn json(&mut self, v: &mut Value) {
        self.walk(v, false);
    }

    fn walk(&mut self, v: &mut Value, versionish: bool) {
        match v {
            Value::String(s) => {
                let r = self.line(s, versionish);
                *s = r;
            }
            Value::Array(a) => a.iter_mut().for_each(|x| self.walk(x, versionish)),
            Value::Object(m) => {
                for (k, x) in m.iter_mut() {
                    let vk = versionish
                        || k.to_ascii_lowercase().contains("version")
                        || k == "packages"
                        || k == "clientBuild";
                    self.walk(x, vk);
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

    fn ipv4(&mut self, s: &str, lan_only: bool) -> String {
        self.scan(s, "ip", "[ip]", |b, i| {
            if i > 0 && (b[i - 1].is_ascii_digit() || b[i - 1] == b'.') {
                return None;
            }
            let mut j = i;
            let mut parts = Vec::new();
            for k in 0..4 {
                let n = b[j..].iter().take_while(|c| c.is_ascii_digit()).count();
                if n == 0 || n > 3 {
                    return None;
                }
                parts.push(std::str::from_utf8(&b[j..j + n]).ok()?.parse::<u16>().ok()?);
                j += n;
                if k < 3 {
                    if b.get(j) != Some(&b'.') {
                        return None;
                    }
                    j += 1;
                }
            }
            if b.get(j).is_some_and(|c| c.is_ascii_digit() || *c == b'.') {
                return None;
            }
            if parts.iter().any(|p| *p > 255) || parts == [127, 0, 0, 1] || parts == [0, 0, 0, 0] {
                return None;
            }
            if lan_only && parts[..2] != [192, 168] && parts[..2] != [169, 254] {
                return None;
            }
            Some(j - i)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patterns() {
        let mut r = Redactor::with_words(&[("persona", "ZorblaxTheGreat"), ("host", "zorblax-deck")]);
        let s = r.line("ZorblaxTheGreat aa:bb:cc:dd:ee:ff 76561198012345678 zorblax-deck 192.168.1.23 fe80::1ff:fe23:4567:890a 127.0.0.1 x@example.com userdata/52079950/config 123e4567-e89b-12d3-a456-426614174000", false);
        assert_eq!(s, "[persona] [mac] [steamid] [host] [ip] [ip] 127.0.0.1 [email] userdata/<account>/config [uuid]");
        assert_eq!(r.line("gamescope 3.16.30.2", true), "gamescope 3.16.30.2");
        assert_eq!(
            r.line("LAN version checker at 192.168.50.7 and 169.254.10.20, build 10.0.0.85", false),
            "LAN version checker at [ip] and [ip], build 10.0.0.85",
            "LAN and link-local addresses go even in text about versions"
        );
        assert_eq!(r.line("1.0.0.85", true), "1.0.0.85");
        assert_eq!(r.line("package version 1.0.0.85-1", false), "package version 1.0.0.85-1");
        assert_eq!(r.line("Zorblaxthegreat's theme", false), "[persona]'s theme");
        assert_eq!(r.line("xZorblaxTheGreat", false), "xZorblaxTheGreat", "only whole words");
        assert_eq!(r.line("1.2.3.4.5", false), "1.2.3.4.5", "not an address");
        let mut v = serde_json::json!({"gamescope": {"version": "3.16.30.2"}, "packages": {"steam": "1.0.0.85-1"}, "note": "at 10.0.0.2"});
        r.json(&mut v);
        assert_eq!(v["gamescope"]["version"], "3.16.30.2");
        assert_eq!(v["packages"]["steam"], "1.0.0.85-1");
        assert_eq!(v["note"], "at [ip]");
        assert_eq!(r.line(&"ab".repeat(20), false), "[hex]");
    }

    #[test]
    fn non_ascii_forms() {
        let mut r = Redactor::with_words(&[("persona", "Z\u{f6}rblax \u{dc}nicode")]);
        assert_eq!(r.line("by Z\u{f6}rblax \u{dc}nicode!", false), "by [persona]!");
        assert_eq!(r.line("by Z?rblax ?nicode!", false), "by [persona]!");
        assert_eq!(r.line("by Z??rblax ??nicode!", false), "by [persona]!");
    }

    #[test]
    fn kv() {
        assert_eq!(kv_line("\t\t\"PersonaName\"\t\t\"A \\\"q\\\" b\"", "PersonaName").as_deref(), Some("A \"q\" b"));
        assert_eq!(kv_line("\"AccountName\" \"x\"", "PersonaName"), None);
    }
}
