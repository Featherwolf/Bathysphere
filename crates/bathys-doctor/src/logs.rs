// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys doctor --logs` (SPEC §10.1): the logs a device report needs, as text after the summary,
//! through the archive's privacy pass ([`crate::redact`]). A line the privacy check still flags
//! after the redaction is left out.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::env::Env;
use crate::fsx::{list_dir, read_small};
use crate::redact::Redactor;

fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

/// hostd's `health` (without `focusAppid`), the last lines of hostd's log in `logs_dir` and, with
/// `include_games` (a plugin's log can name the games you opened), of each plugin's log there,
/// and this boot's journal of hostd's unit and of the root helper.
pub fn logs(env: &Env, logs_dir: &Path, health: Option<Value>, include_games: bool) -> String {
    let mut red = Redactor::for_env(env);
    let mut out = String::from(
        "\n== Logs ==\nRedacted like the report; a line the privacy check still flags is left out.\nRead them before you send them.\n",
    );
    let mut section = |title: &str, text: &str| {
        out.push_str(&format!("\n-- {title}\n"));
        for l in red.text(text).lines() {
            let clean = bathys_proto::doctor::privacy_issues(&Value::String(l.into()), include_games).is_empty();
            out.push_str(if clean { l } else { "[left out by the privacy check]" });
            out.push('\n');
        }
    };
    let health = health.map(|mut h| {
        h.as_object_mut().map(|m| m.remove("focusAppid"));
        serde_json::to_string_pretty(&h).unwrap_or_default()
    });
    section("hostd's health", health.as_deref().unwrap_or("hostd did not answer"));
    let file = |name: &str| read_small(&env.p(logs_dir.join(name)), 4 << 20).unwrap_or_default();
    section("hostd's log, last 200 lines", &tail(&file("hostd.log"), 200));
    let plugins: Vec<String> =
        list_dir(&env.p(logs_dir)).into_iter().filter(|n| n.ends_with(".log") && n != "hostd.log").collect();
    for n in plugins.iter().filter(|_| include_games) {
        section(&format!("{}'s log, last 100 lines", n.trim_end_matches(".log")), &tail(&file(n), 100));
    }
    if !include_games && !plugins.is_empty() {
        section("the plugins' logs are left out: they can name the games you opened (--consent includeGameNames)", "");
    }
    let journal = |what: &[&str], n: &str| {
        let mut argv = vec!["journalctl"];
        argv.extend_from_slice(what);
        argv.extend_from_slice(&["-b", "-n", n, "-o", "short-iso", "--no-pager"]);
        env.runner
            .run(&argv, Duration::from_secs(10))
            .map_or_else(|| "journalctl is not available".to_owned(), |o| format!("{}{}", o.stdout, o.stderr))
    };
    section(
        "journal of bathysphere-hostd.service, this boot, last 50 lines",
        &journal(&["--user", "-u", "bathysphere-hostd.service"], "50"),
    );
    section(
        "journal of the root helper, this boot, last 100 lines",
        &journal(&["--system", "-u", "bathysphere-helper.service", "-u", "bathysphere-helper.socket"], "100"),
    );
    out
}
