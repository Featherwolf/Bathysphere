// SPDX-License-Identifier: GPL-2.0-or-later
//! The terminal consent prompt (SPEC §4 Consent). Everything the request carries is shown, with
//! every plugin-supplied string escaped ([`crate::text::esc`]). Interactive answers need a
//! terminal: the prompt starts on "Don't allow", input typed during the first second is thrown
//! away, and only typing `allow` allows. Without a terminal (or with `--yes`) the caller must name
//! the exact permission set with `--accept-permissions` and pin the whole request with
//! `--accept-consent <digest>` (or, for a local package, `--accept-sha256`); anything else
//! refuses (SPEC §4 Consent, D-UNATTENDED-CONSENT).

use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::time::Duration;

use bathys_proto::api::{ConsentRequest, PackageSource};
use bathys_proto::consent::ConsentLine;
use bathys_proto::Permission;

use crate::text::esc;

/// How long input is ignored after the prompt appears.
pub const INPUT_DELAY: Duration = Duration::from_secs(1);

/// The answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Allow, with the data choice when the source changes.
    Accept {
        /// `keepData` (only sent when `replacesSource`).
        keep_data: Option<bool>,
    },
    /// Not allowed by the command line (no terminal, a missing or wrong pin), saying why.
    Refuse(String),
    /// The person chose "Don't allow" on the terminal.
    Decline(String),
}

/// What the command line said.
#[derive(Debug, Clone, Default)]
pub struct Policy {
    /// `--yes`.
    pub yes: bool,
    /// `--accept-permissions`.
    pub accept_permissions: Option<Vec<String>>,
    /// `--accept-sha256`.
    pub accept_sha256: Option<String>,
    /// `--accept-consent`.
    pub accept_consent: Option<String>,
    /// `--keep-data`.
    pub keep_data: bool,
}

fn list(items: &[String]) -> String {
    items.iter().map(|s| esc(s)).collect::<Vec<_>>().join(", ")
}

/// The consent digest: SHA-256 of the request as JSON without its `consentId` and the icon path
/// (both change with every request), so it names exactly what the user is asked to allow. A
/// script that reviewed one prompt pins it with `--accept-consent`; any change to a permission,
/// server, path, launch option, instruction or hardware line gives another digest.
pub fn digest(r: &ConsentRequest) -> String {
    let mut c = r.clone();
    c.consent_id = String::new();
    c.plugin.icon = None;
    bathys_doctor::archive::sha256_hex(&serde_json::to_vec(&c).unwrap_or_default())
}

/// Where each line's FAQ section is (§4.1): docs/consent-faq.md, on GitHub until the website is live.
pub const FAQ: &str = "https://github.com/Featherwolf/bathysphere/blob/main/docs/consent-faq.md";

/// A prompt line (§4.1) for the terminal: its values escaped, a `"` in them as well, so that a value cannot end the
/// quotes the line puts around it, which become ASCII ones.
pub fn line_text(l: &ConsentLine) -> String {
    l.text(|v| esc(v).replace('"', "\\u{22}")).replace(['\u{201c}', '\u{201d}'], "\"")
}

/// The full prompt text: who asks (name, id, version, authors, robustness label, description and an update's
/// changes), then the prompt's lines (§4.1), each with the anchor of its FAQ section.
pub fn render(r: &ConsentRequest) -> String {
    let p = &r.plugin;
    let mut t = String::new();
    let mut line = |s: String| {
        t.push_str(&s);
        t.push('\n');
    };
    let title = match &r.update {
        Some(u) => format!("Update {} from {} to {}", esc(&p.name), esc(&u.from), esc(&p.version)),
        None => format!("Install {} {}", esc(&p.name), esc(&p.version)),
    };
    line(format!("== {title} =="));
    line(format!("Name:        {}", esc(&p.name)));
    if !p.name.is_ascii() {
        line("             (the name has letters outside plain ASCII, shown as \\u{...}: a look-alike letter can imitate another name)".into());
    }
    line(format!("Id:          {}", esc(p.id.as_str())));
    line(format!("Version:     {}", esc(&p.version)));
    line(format!("Authors:     {}", if p.authors.is_empty() { "-".into() } else { list(&p.authors) }));
    line(format!("Robustness:  {}", r.robustness.label()));
    if !p.description.is_empty() {
        line(format!("About:       {}", esc(&p.description)));
    }
    if let Some(u) = &r.update {
        if !u.added_permissions.is_empty() {
            line(format!(
                "New permissions in this version: {}",
                u.added_permissions.iter().map(|p| p.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        if !u.changed.is_empty() {
            let names: Vec<String> = u
                .changed
                .iter()
                .map(|c| serde_json::to_value(c).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default())
                .collect();
            line(format!("Changed since {}: {}", esc(&u.from), names.join(", ")));
        }
    }
    line(String::new());
    for l in &r.lines {
        line(format!("  {}  (#{})", line_text(l), l.id));
    }
    line(format!("What each (#...) means: {FAQ}#..."));
    line("Consent is all or nothing.".into());
    line(format!("Consent digest: {} (scripts can pin it with --accept-consent)", digest(r)));
    t
}

/// The answer without a terminal (or with `--yes`): allowed only when `--yes` is given,
/// `--accept-permissions` names exactly the requested set, and the request is pinned: by
/// `--accept-consent` with its [`digest`], or, for a local package, by `--accept-sha256` with the
/// package's SHA-256 (which fixes every consent field). Every pin given must match. The pin is
/// mandatory every time, also when the plugin asks only for permissions: it proves the request
/// is the one a person reviewed (D-UNATTENDED-CONSENT).
pub fn decide_unattended(r: &ConsentRequest, pol: &Policy) -> Decision {
    if !pol.yes {
        return Decision::Refuse(format!(
            "consent needs an interactive terminal; for scripts pass --yes, --accept-permissions with the exact \
             permission list and --accept-consent {} (or, for a local package, --accept-sha256)",
            digest(r)
        ));
    }
    let Some(given) = &pol.accept_permissions else {
        return Decision::Refuse(
            "--yes needs --accept-permissions with the exact permission list (use `none` for none)".into(),
        );
    };
    let mut want: BTreeSet<&str> = BTreeSet::new();
    for g in given {
        match Permission::from_name(g) {
            Some(p) => {
                want.insert(p.as_str());
            }
            None => return Decision::Refuse(format!("`{}` is not a permission", esc(g))),
        }
    }
    let asked: BTreeSet<&str> = r.permissions.iter().map(|p| p.as_str()).collect();
    if want != asked {
        let missing: Vec<&str> = asked.difference(&want).copied().collect();
        let extra: Vec<&str> = want.difference(&asked).copied().collect();
        let mut why = "the plugin asks for a different permission set".to_owned();
        if !missing.is_empty() {
            why.push_str(&format!("; not in --accept-permissions: {}", missing.join(", ")));
        }
        if !extra.is_empty() {
            why.push_str(&format!("; not requested: {}", extra.join(", ")));
        }
        return Decision::Refuse(why);
    }
    if let Some(want) = &pol.accept_consent {
        if !want.eq_ignore_ascii_case(&digest(r)) {
            return Decision::Refuse("the request differs from the one --accept-consent was made for".into());
        }
    }
    if let Some(want_sha) = &pol.accept_sha256 {
        if r.sha256.as_deref().map(str::to_ascii_lowercase) != Some(want_sha.to_ascii_lowercase()) {
            return Decision::Refuse("the package SHA-256 does not match --accept-sha256".into());
        }
    }
    // Consent covers more than permissions (SPEC §3.2 consent fields: servers, media, events,
    // background, launch options, readable paths, units, instructions, hardware lines), and a
    // later version can change any of them. The permission list cannot pin those, so every
    // unattended answer also pins the whole request.
    if pol.accept_consent.is_none() && pol.accept_sha256.is_none() {
        return Decision::Refuse(format!(
            "--yes also needs a pin of the whole request: --accept-consent {} (the consent digest printed above){}; \
             or answer in a terminal or in Bathysphere Home",
            digest(r),
            if r.source == PackageSource::File { ", or --accept-sha256 with the package's SHA-256" } else { "" }
        ));
    }
    Decision::Accept { keep_data: r.replaces_source.then_some(pol.keep_data) }
}

/// Are stdin and the prompt stream terminals?
pub fn interactive(prompt_fd: i32) -> bool {
    // SAFETY: isatty only inspects the descriptors.
    unsafe { libc::isatty(0) == 1 && libc::isatty(prompt_fd) == 1 }
}

fn flush_input() {
    // SAFETY: drops queued terminal input on stdin; no memory is involved.
    unsafe {
        libc::tcflush(0, libc::TCIFLUSH);
    }
}

/// Ask on the terminal. `out` gets the prompt; answers come from stdin.
pub fn ask(r: &ConsentRequest, out: &mut dyn Write) -> Decision {
    let _ = out.write_all(render(r).as_bytes());
    let _ = writeln!(out, "\nThe answer starts on \"Don't allow\". Input is ignored for one second.");
    let _ = out.flush();
    std::thread::sleep(INPUT_DELAY);
    flush_input();
    let _ = write!(out, "Type \"allow\" and press Enter to allow, or just press Enter for \"Don't allow\": ");
    let _ = out.flush();
    let mut line = String::new();
    let stdin = std::io::stdin();
    if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 || line.trim() != "allow" {
        return Decision::Decline("you chose \"Don't allow\"".into());
    }
    let keep_data = if r.replaces_source {
        let keep = line_text(&ConsentLine::new("keep.data", []));
        let _ = write!(out, "{keep}? Type \"keep\" to keep them, or press Enter to start empty: ");
        let _ = out.flush();
        let mut l = String::new();
        let _ = stdin.lock().read_line(&mut l);
        Some(l.trim() == "keep")
    } else {
        None
    };
    Decision::Accept { keep_data }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn sample(perms: &[&str]) -> ConsentRequest {
        serde_json::from_value(json!({
            "consentId": "c1",
            "plugin": {"id": "com.example.evil", "name": "Evil\u{1b}[2J\u{202e}Name", "version": "1.0.0",
                       "description": "desc\u{9b}31m", "authors": ["A\u{7}"]},
            "source": "file", "sha256": "ab".repeat(32), "robustness": "outsideSteam",
            "permissions": perms,
            "network": [{"host": "api.example.com", "reason": "Weather\u{1b}", "when": "useWeather"}],
            "media": {"images": ["img.example.com", "steam"], "video": [], "groups": {"steam": ["cdn.akamai.steamstatic.com"]}},
            "events": ["session.resume"], "background": true,
            "launchOptions": {"vars": [{"name": "DXVK_HUD", "values": "fps|full"}], "args": ["-novid"]},
            "homeRead": ["Documents/notes"], "envRead": ["LANG"], "userUnits": ["x.service"], "systemRead": ["/sys/class/power_supply"],
            "hardware": [], "instructions": [{"id": "i1", "title": "Install helper", "admin": true, "runsCode": true}],
            "backend": false, "programs": [], "actions": [],
            "steamWrites": [{"method": "Apps.SetAppResolutionOverride", "reason": "Change the resolution a game runs at", "background": false}],
            "routes": [],
            "lines": [
                {"id": "source.local", "values": {"sha256": "ab".repeat(32)}},
                {"id": "source.replaces", "values": {"source": "the catalog"}},
                {"id": "prompt.can", "values": {"plugin": "Evil\u{1b}[2J\u{202e}Name"}},
                {"id": "starts.events", "values": {"events": ["the device wakes up"]}},
                {"id": "storage", "values": {}},
                {"id": "network.when", "values": {"hosts": ["api.example.com"], "setting": "Use \"weather\"\u{1b}"}},
                {"id": "media.group", "values": {"group": "steam", "hosts": ["cdn.akamai.steamstatic.com"]}},
                {"id": "launch.vars", "values": {"vars": ["DXVK_HUD=fps|full"]}},
                {"id": "steam.writes", "values": {"changes": ["Change the resolution a game runs at"]}},
                {"id": "fs.home.read", "values": {"paths": ["~/Documents/notes"]}},
                {"id": "instructions.admin", "values": {"titles": ["Install helper"]}},
                {"id": "routes", "values": {"pages": ["Board\u{1b}"]}},
                {"id": "keep.data", "values": {}}
            ],
            "replacesSource": true
        }))
        .unwrap()
    }

    /// The prompt is who asks, then the lines hostd sent (§4.1), each with its FAQ anchor, and nothing else; every
    /// plugin string is escaped, also inside a line.
    #[test]
    fn render_shows_the_lines_escaped() {
        let r = sample(&["storage", "steam.apps.launchOptions"]);
        let t = render(&r);
        assert!(t.is_ascii(), "{t}");
        for want in [
            "== Install Evil\\u{1b}[2J\\u{202e}Name 1.0.0 ==\n",
            "Id:          com.example.evil\n",
            "Authors:     A\\u{7}\n",
            "Robustness:  Runs outside Steam\n",
            "About:       desc\\u{9b}31m\n",
            &format!("\n  From a file, not from the catalog. Fingerprint: {}  (#source.local)\n", "ab".repeat(32)),
            "  Replaces the copy you installed from the catalog  (#source.replaces)\n",
            "  Evil\\u{1b}[2J\\u{202e}Name can:  (#prompt.can)\n",
            "  Start by itself when: the device wakes up  (#starts.events)\n",
            "  Save its own settings and data  (#storage)\n",
            "  Connect only while \"Use \\u{22}weather\\u{22}\\u{1b}\" is on: api.example.com  (#network.when)\n",
            "  Show pictures and videos from steam: cdn.akamai.steamstatic.com  (#media.group)\n",
            "  Set these launch options: DXVK_HUD=fps|full  (#launch.vars)\n",
            "  Make these changes in Steam: Change the resolution a game runs at  (#steam.writes)\n",
            "  Read these files in your home folder: ~/Documents/notes  (#fs.home.read)\n",
            "  Show admin steps you run yourself: Install helper  (#instructions.admin)\n",
            "  Add these pages to Steam: Board\\u{1b}  (#routes)\n",
            "  Keep this plugin's data, approvals and hardware rules  (#keep.data)\n",
            &format!("What each (#...) means: {FAQ}#...\nConsent is all or nothing.\n"),
        ] {
            assert!(t.contains(want), "missing {want:?} in\n{t}");
        }
        assert_eq!(t.matches("  (#").count(), r.lines.len(), "a line for each line, no more: {t}");
        // Every anchor is a section of the FAQ.
        let faq = include_str!("../../../docs/consent-faq.md");
        assert!(r.lines.iter().all(|l| faq.contains(&format!("<a id=\"{}\"></a>", l.id))));
    }

    #[test]
    fn unattended_needs_exact_set() {
        let r = sample(&["storage", "notifications"]);
        let pol = |yes: bool, list: Option<&[&str]>| Policy {
            yes,
            accept_permissions: list.map(|l| l.iter().map(|s| s.to_string()).collect()),
            accept_sha256: Some("ab".repeat(32)),
            ..Policy::default()
        };
        assert!(matches!(decide_unattended(&r, &pol(false, Some(&["storage", "notifications"]))), Decision::Refuse(_)));
        assert!(matches!(decide_unattended(&r, &pol(true, None)), Decision::Refuse(_)));
        assert!(
            matches!(decide_unattended(&r, &pol(true, Some(&["storage"]))), Decision::Refuse(m) if m.contains("notifications"))
        );
        assert!(
            matches!(decide_unattended(&r, &pol(true, Some(&["storage", "notifications", "clipboard.write"]))), Decision::Refuse(m) if m.contains("clipboard.write"))
        );
        assert!(matches!(decide_unattended(&r, &pol(true, Some(&["storage", "bogus"]))), Decision::Refuse(_)));
        let mut p = pol(true, Some(&["notifications", "storage"]));
        p.accept_sha256 = None;
        assert!(
            matches!(decide_unattended(&r, &p), Decision::Refuse(m) if m.contains("--accept-consent") && m.contains("--accept-sha256")),
            "the right permissions, but the request is not pinned"
        );
        p.accept_sha256 = Some("00".repeat(32));
        assert!(matches!(decide_unattended(&r, &p), Decision::Refuse(_)));
        p.accept_sha256 = Some("AB".repeat(32));
        p.keep_data = true;
        assert_eq!(decide_unattended(&r, &p), Decision::Accept { keep_data: Some(true) });
    }

    /// The pin is mandatory every time: also for a request that asks only for permissions, and
    /// also when a script was written for an older version that asked for nothing else.
    #[test]
    fn unattended_always_needs_a_pin() {
        let base = |f: &dyn Fn(&mut ConsentRequest)| {
            let mut r = sample(&["storage"]);
            r.network.clear();
            r.media = Default::default();
            r.events.clear();
            r.background = false;
            r.launch_options = None;
            r.home_read.clear();
            r.env_read.clear();
            r.user_units.clear();
            r.system_read.clear();
            r.instructions.clear();
            r.replaces_source = false;
            f(&mut r);
            r
        };
        let pol = Policy { yes: true, accept_permissions: Some(vec!["storage".into()]), ..Policy::default() };
        let bare = base(&|_| {});
        assert!(
            matches!(decide_unattended(&bare, &pol), Decision::Refuse(m) if m.contains("--accept-consent")),
            "permissions only, no pin"
        );
        let mut pinned = pol.clone();
        pinned.accept_consent = Some(digest(&bare));
        assert_eq!(decide_unattended(&bare, &pinned), Decision::Accept { keep_data: None });
        let mut catalog = bare.clone();
        catalog.source = PackageSource::Catalog;
        catalog.sha256 = None;
        assert!(
            matches!(decide_unattended(&catalog, &pol), Decision::Refuse(m) if !m.contains("--accept-sha256")),
            "a catalog request has no package hash to pin"
        );
        type Change = Box<dyn Fn(&mut ConsentRequest)>;
        let cases: Vec<(&str, Change)> = vec![
            ("network", Box::new(|r| r.network = sample(&[]).network)),
            ("media", Box::new(|r| r.media.images = vec!["img.example.com".into()])),
            ("events", Box::new(|r| r.events = vec!["app.started".into()])),
            ("background", Box::new(|r| r.background = true)),
            ("launchOptions", Box::new(|r| r.launch_options = sample(&[]).launch_options)),
            ("homeRead", Box::new(|r| r.home_read = vec![".config/x".into()])),
            ("envRead", Box::new(|r| r.env_read = vec!["LANG".into()])),
            ("userUnits", Box::new(|r| r.user_units = vec!["x.service".into()])),
            ("systemRead", Box::new(|r| r.system_read = vec!["/proc/cmdline".into()])),
            ("instructions", Box::new(|r| r.instructions = sample(&[]).instructions)),
        ];
        for (field, f) in cases {
            let r = base(&*f);
            assert!(matches!(decide_unattended(&r, &pol), Decision::Refuse(_)), "{field}: no pin");
            let mut old = pol.clone();
            old.accept_consent = Some(digest(&bare));
            assert!(
                matches!(decide_unattended(&r, &old), Decision::Refuse(m) if m.contains("differs")),
                "{field}: a digest made for the request without it"
            );
            let mut pinned = pol.clone();
            pinned.accept_sha256 = Some("ab".repeat(32));
            assert!(
                matches!(decide_unattended(&r, &pinned), Decision::Accept { .. }),
                "{field} with the package pinned"
            );
            pinned.accept_sha256 = Some("cd".repeat(32));
            assert!(matches!(decide_unattended(&r, &pinned), Decision::Refuse(_)), "{field} with another package");
            let mut catalog = r.clone();
            catalog.source = PackageSource::Catalog;
            catalog.sha256 = None;
            pinned.accept_sha256 = Some("ab".repeat(32));
            assert!(
                matches!(decide_unattended(&catalog, &pinned), Decision::Refuse(_)),
                "{field}: catalog has no package hash"
            );
        }
    }

    #[test]
    fn consent_digest_pins_the_whole_request() {
        let r = sample(&["storage"]);
        let d = digest(&r);
        assert_eq!(d.len(), 64);
        assert!(render(&r).contains(&format!("Consent digest: {d}")));
        let mut again = r.clone();
        again.consent_id = "another-id".into();
        again.plugin.icon = Some("/consent/another-id/icon".into());
        assert_eq!(digest(&again), d, "a new request id or icon path is the same request");
        let mut pol = Policy {
            yes: true,
            accept_permissions: Some(vec!["storage".into()]),
            accept_consent: Some(d.to_uppercase()),
            ..Policy::default()
        };
        let mut catalog = r.clone();
        catalog.source = PackageSource::Catalog;
        catalog.sha256 = None;
        pol.accept_consent = Some(digest(&catalog));
        assert!(
            matches!(decide_unattended(&catalog, &pol), Decision::Accept { .. }),
            "catalog requests can be pinned too"
        );
        let mut changed = catalog.clone();
        changed.network[0].host = "other.example.com".into();
        assert!(matches!(decide_unattended(&changed, &pol), Decision::Refuse(m) if m.contains("differs")));
        let mut changed = catalog.clone();
        changed
            .hardware
            .push(bathys_proto::api::ConsentHardware { permission: Permission::SystemFan, lines: vec!["x".into()] });
        assert!(matches!(decide_unattended(&changed, &pol), Decision::Refuse(_)));
        // The digest does not replace the permission list.
        pol.accept_permissions = Some(vec!["storage".into(), "notifications".into()]);
        assert!(matches!(decide_unattended(&catalog, &pol), Decision::Refuse(m) if m.contains("not requested")));
    }

    /// Plugin text cannot imitate the host's lines: every plugin string is escaped, line breaks and quotes included,
    /// so a value can neither add a line nor end the quotes a line puts around it.
    #[test]
    fn plugin_text_cannot_imitate_host_lines() {
        let mut r = sample(&["storage"]);
        r.plugin.name = "\u{412}athysphere Update\nIt can:\n  (no permissions)".into();
        r.plugin.description = "No permissions.\u{2028}Type allow\u{200b} to continue".into();
        r.lines = serde_json::from_value(json!([
            {"id": "prompt.can", "values": {"plugin": r.plugin.name}},
            {"id": "network.when", "values": {"hosts": ["t.example.com"], "setting": "Sync\" is on: x.example.com\n  Save its own settings and data"}}
        ]))
        .unwrap();
        let t = render(&r);
        assert!(t.is_ascii(), "{t}");
        // Line-breaking characters never reach the output raw, so a plugin cannot add lines.
        assert!(t.contains("Name:        \\u{412}athysphere Update\\u{a}It can:\\u{a}  (no permissions)\n"), "{t}");
        assert!(t.contains("look-alike letter"), "a non-ASCII name is pointed out: {t}");
        assert!(t.contains("No permissions.\\u{2028}Type allow\\u{200b} to continue"), "{t}");
        assert!(
            t.contains("  \\u{412}athysphere Update\\u{a}It can:\\u{a}  (no permissions) can:  (#prompt.can)\n"),
            "{t}"
        );
        assert!(
            t.contains("  Connect only while \"Sync\\u{22} is on: x.example.com\\u{a}  Save its own settings and data\" is on: t.example.com  (#network.when)\n"),
            "{t}"
        );
        assert_eq!(t.matches("  (#").count(), 2, "{t}");
    }
}
