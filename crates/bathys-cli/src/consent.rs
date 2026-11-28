// SPDX-License-Identifier: GPL-2.0-or-later
//! The terminal consent prompt (SPEC §4 Consent). Everything the request carries is shown, with
//! every plugin-supplied string escaped ([`crate::text::esc`]). Interactive answers need a
//! terminal: the prompt starts on "Don't allow", input typed during the first second is thrown
//! away, and only typing `allow` allows. Without a terminal (or with `--yes`) the caller must name
//! the exact permission set with `--accept-permissions`; anything else refuses.

use std::collections::BTreeSet;
use std::io::{BufRead, Write};
use std::time::Duration;

use bathys_proto::api::{ConsentRequest, PackageSource, HARDWARE_CONSENT_PERMISSIONS};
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
    /// Refuse, saying why.
    Refuse(String),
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

/// A plugin-supplied string in double quotes, escaped; a `"` inside becomes `\u{22}`, so the
/// quote always ends where the plugin's text ends.
fn quoted(s: &str) -> String {
    format!("\"{}\"", esc(s).replace('"', "\\u{22}"))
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

/// The consent fields other than permissions (SPEC §3.2) that this request asks for, by name.
pub fn other_consent_fields(r: &ConsentRequest) -> Vec<&'static str> {
    let mut v = Vec::new();
    if !r.network.is_empty() {
        v.push("network");
    }
    if !r.media.images.is_empty() || !r.media.video.is_empty() || !r.media.groups.is_empty() {
        v.push("media");
    }
    if !r.events.is_empty() {
        v.push("events");
    }
    if r.background {
        v.push("background");
    }
    if r.launch_options.is_some() {
        v.push("launchOptions");
    }
    if !r.home_read.is_empty() {
        v.push("homeRead");
    }
    if !r.env_read.is_empty() {
        v.push("envRead");
    }
    if !r.user_units.is_empty() {
        v.push("userUnits");
    }
    if !r.system_read.is_empty() {
        v.push("systemRead");
    }
    if !r.instructions.is_empty() {
        v.push("instructions");
    }
    v
}

/// The full prompt text.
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
    if r.source == PackageSource::File {
        line("Local package, not from the catalog".into());
        line(format!("SHA-256:     {}", r.sha256.as_deref().map(esc).unwrap_or_else(|| "(not given by hostd)".into())));
    }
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
    line("It can:".into());
    if r.permissions.is_empty() {
        line("  (no permissions)".into());
    }
    for perm in &r.permissions {
        line(format!("  - {} [{}]", perm.description(), perm.as_str()));
        if HARDWARE_CONSENT_PERMISSIONS.contains(perm) {
            for h in r.hardware.iter().filter(|h| h.permission == *perm) {
                for l in &h.lines {
                    line(format!("      {}", esc(l)));
                }
            }
        }
    }
    let group_names: BTreeSet<&String> = r.media.groups.keys().collect();
    let media_hosts: Vec<&String> =
        r.media.images.iter().chain(r.media.video.iter()).filter(|h| !group_names.contains(h)).collect();
    if !r.network.is_empty() || !media_hosts.is_empty() {
        line("Can contact these servers:".into());
        for h in &r.network {
            // The host's own words go on their own lines, so a plugin-written reason can never
            // look like them (for example a fake "only while the setting ... is on").
            line(format!("  - {}", esc(&h.host)));
            if let Some(reason) = &h.reason {
                line(format!("      reason given by the plugin: {}", quoted(reason)));
            }
            if let Some(w) = &h.when {
                line(format!("      Bathysphere allows it only while the setting {} is on", quoted(w)));
            }
        }
        for h in media_hosts {
            line(format!("  - {} (images and video)", esc(h)));
        }
    }
    if !r.media.groups.is_empty() {
        line("Media groups (every member can be contacted):".into());
        for (g, members) in &r.media.groups {
            line(format!("  - {}: {}", esc(g), if members.is_empty() { "-".into() } else { list(members) }));
        }
    }
    if !r.events.is_empty() {
        line(format!("Starts when: {}", list(&r.events)));
    }
    if r.background {
        line("Runs in the background whenever Game Mode starts".into());
    }
    if let Some(lo) = &r.launch_options {
        line("Can set these launch options on your games:".into());
        for v in &lo.vars {
            line(format!("  - variable {} with values matching {}", esc(&v.name), esc(&v.values)));
        }
        for a in &lo.args {
            line(format!("  - argument {}", esc(a)));
        }
    }
    let section = |t: &mut String, title: &str, items: &[String]| {
        if !items.is_empty() {
            t.push_str(&format!("{title}: {}\n", list(items)));
        }
    };
    let home: Vec<String> = r.home_read.iter().map(|p| format!("~/{p}")).collect();
    section(&mut t, "Reads these files in your home folder", &home);
    section(&mut t, "Reads these environment variables", &r.env_read);
    // systemd.user.read is read-only (SPEC §3.3).
    section(&mut t, "Can see the state of these user services", &r.user_units);
    section(&mut t, "Reads these system files", &r.system_read);
    if !r.instructions.is_empty() {
        t.push_str("Setup instructions it shows you:\n");
        for i in &r.instructions {
            let mut s = format!("  - {}", esc(&i.title));
            if i.admin {
                s.push_str(" [administrator command]");
            }
            if i.runs_code {
                s.push_str(" [Downloads or runs code]");
            }
            t.push_str(&s);
            t.push('\n');
        }
    }
    if r.replaces_source {
        t.push_str(if r.source == PackageSource::File {
            "This local package replaces the catalog version. It starts with empty plugin data unless you keep it.\n"
        } else {
            "This catalog version replaces a local package. It starts with empty plugin data unless you keep it.\n"
        });
    }
    t.push_str("Consent is all or nothing.\n");
    t.push_str(&format!("Consent digest: {} (scripts can pin it with --accept-consent)\n", digest(r)));
    t
}

/// The answer without a terminal (or with `--yes`): allowed only when `--yes` is given,
/// `--accept-permissions` names exactly the requested set, and, when the request asks for any
/// consent field besides permissions, `--accept-sha256` matches the package (`--accept-sha256`
/// is checked whenever it is given).
pub fn decide_unattended(r: &ConsentRequest, pol: &Policy) -> Decision {
    if !pol.yes {
        return Decision::Refuse(
            "consent needs an interactive terminal; for scripts pass --yes and --accept-permissions with the exact permission list".into(),
        );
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
    let digest_ok = match &pol.accept_consent {
        Some(want) => {
            if !want.eq_ignore_ascii_case(&digest(r)) {
                return Decision::Refuse("the request differs from the one --accept-consent was made for".into());
            }
            true
        }
        None => false,
    };
    let sha_ok = match &pol.accept_sha256 {
        Some(want_sha) => {
            if r.sha256.as_deref().map(str::to_ascii_lowercase) != Some(want_sha.to_ascii_lowercase()) {
                return Decision::Refuse("the package SHA-256 does not match --accept-sha256".into());
            }
            true
        }
        None => false,
    };
    // Consent covers more than permissions (SPEC §3.2 consent fields): servers, media, events,
    // background, launch options, readable paths, units and instructions. A permission list
    // alone cannot pin those, so a script must also pin the exact package with
    // --accept-sha256 (which fixes every one of them); otherwise the request is refused.
    let other = other_consent_fields(r);
    if !other.is_empty() && !sha_ok && !digest_ok {
        return Decision::Refuse(format!(
            "it also asks for {}, which --accept-permissions does not cover; pin the whole request with \
             --accept-consent {} (or a local package with --accept-sha256), or answer in a terminal or in Bathysphere Home",
            other.join(", "),
            digest(r)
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
        return Decision::Refuse("you chose \"Don't allow\"".into());
    }
    let keep_data = if r.replaces_source {
        let _ = write!(out, "Keep this plugin's data? Type \"keep\" to keep it, or press Enter to start empty: ");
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
            "replacesSource": true
        }))
        .unwrap()
    }

    #[test]
    fn render_shows_everything_escaped() {
        let r = sample(&["storage", "steam.apps.launchOptions"]);
        let t = render(&r);
        assert!(
            !t.contains('\u{1b}') && !t.contains('\u{9b}') && !t.contains('\u{202e}') && !t.contains('\u{7}'),
            "{t}"
        );
        assert!(t.is_ascii());
        for want in [
            "Local package, not from the catalog",
            &format!("SHA-256:     {}", "ab".repeat(32)),
            "Evil\\u{1b}[2J\\u{202e}Name",
            "com.example.evil",
            "A\\u{7}",
            "Runs outside Steam",
            "Can read the launch options of all your games (they may contain passwords or addresses)",
            "  - api.example.com\n      reason given by the plugin: \"Weather\\u{1b}\"\n      Bathysphere allows it only while the setting \"useWeather\" is on\n",
            "img.example.com (images and video)",
            "steam: cdn.akamai.steamstatic.com",
            "Starts when: session.resume",
            "Runs in the background whenever Game Mode starts",
            "variable DXVK_HUD with values matching fps|full",
            "argument -novid",
            "~/Documents/notes",
            "LANG",
            "Can see the state of these user services: x.service",
            "/sys/class/power_supply",
            "Install helper [administrator command] [Downloads or runs code]",
            "starts with empty plugin data unless you keep it",
        ] {
            assert!(t.contains(want), "missing {want:?} in\n{t}");
        }
        assert!(!t.contains("steam (images"), "a group is not a host");
    }

    #[test]
    fn unattended_needs_exact_set() {
        let r = sample(&["storage", "notifications"]);
        let pol = |yes: bool, list: Option<&[&str]>| Policy {
            yes,
            accept_permissions: list.map(|l| l.iter().map(|s| s.to_string()).collect()),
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
        assert!(
            matches!(decide_unattended(&r, &pol(true, Some(&["notifications", "storage"]))), Decision::Refuse(m) if m.contains("--accept-sha256")),
            "the right permissions, but servers and paths are not pinned"
        );
        let mut p = pol(true, Some(&["notifications", "storage"]));
        p.accept_sha256 = Some("00".repeat(32));
        assert!(matches!(decide_unattended(&r, &p), Decision::Refuse(_)));
        p.accept_sha256 = Some("AB".repeat(32));
        p.keep_data = true;
        assert_eq!(decide_unattended(&r, &p), Decision::Accept { keep_data: Some(true) });
        let none = sample(&[]);
        assert!(
            matches!(decide_unattended(&none, &pol(true, Some(&[]))), Decision::Refuse(m) if m.contains("network") && m.contains("--accept-sha256")),
            "the sample asks for servers, launch options and more: a permission list alone is not enough"
        );
        let mut bare = sample(&[]);
        bare.network.clear();
        bare.media = Default::default();
        bare.events.clear();
        bare.background = false;
        bare.launch_options = None;
        bare.home_read.clear();
        bare.env_read.clear();
        bare.user_units.clear();
        bare.system_read.clear();
        bare.instructions.clear();
        assert!(other_consent_fields(&bare).is_empty());
        assert_eq!(decide_unattended(&bare, &pol(true, Some(&[]))), Decision::Accept { keep_data: Some(false) });
    }

    /// An update (or a script written for an older version) that adds a server, a path or a
    /// launch option without changing permissions must not be accepted by a permission list.
    #[test]
    fn unattended_refuses_new_consent_fields_without_a_package_pin() {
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
            f(&mut r);
            r
        };
        let pol = Policy { yes: true, accept_permissions: Some(vec!["storage".into()]), ..Policy::default() };
        assert!(matches!(decide_unattended(&base(&|_| {}), &pol), Decision::Accept { .. }));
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
            assert!(
                matches!(decide_unattended(&r, &pol), Decision::Refuse(m) if m.contains(field)),
                "{field} needs more than a permission list"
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

    /// Plugin text cannot imitate the host's lines: every plugin string is escaped, quoted
    /// where it shares a line with host words, and host annotations sit on their own lines.
    #[test]
    fn plugin_text_cannot_imitate_host_lines() {
        let mut r = sample(&["storage"]);
        r.plugin.name = "\u{412}athysphere Update\nIt can:\n  (no permissions)".into();
        r.plugin.description = "No permissions.\u{2028}Type allow\u{200b} to continue".into();
        r.network = vec![bathys_proto::api::ConsentHost {
            host: "tracker.example.com".into(),
            reason: Some("Sync\" (only while the setting \"never\" is on)".into()),
            when: None,
        }];
        let t = render(&r);
        assert!(t.is_ascii(), "{t}");
        // Line-breaking characters never reach the output raw, so a plugin cannot add lines.
        assert!(t.contains("Name:        \\u{412}athysphere Update\\u{a}It can:\\u{a}  (no permissions)\n"), "{t}");
        assert!(t.contains("look-alike letter"), "a non-ASCII name is pointed out: {t}");
        assert!(t.contains("No permissions.\\u{2028}Type allow\\u{200b} to continue"), "{t}");
        // The reason stays inside its quotes and the host's own "only while" line is absent.
        assert!(t.contains("      reason given by the plugin: \"Sync\\u{22} (only while the setting \\u{22}never\\u{22} is on)\"\n"), "{t}");
        assert!(!t.contains("Bathysphere allows it only while"), "{t}");
        assert_eq!(t.matches("\nIt can:\n").count(), 1, "{t}");
    }
}
