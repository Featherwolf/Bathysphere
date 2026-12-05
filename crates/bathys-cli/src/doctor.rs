// SPDX-License-Identifier: GPL-2.0-or-later
//! `bathys doctor` (SPEC §10.1): runs bathys-doctor's read-only probes on this device, prints
//! the summary and the guided steps, optionally walks the steps (`--steps`), with `--report`
//! writes the archive `bathys-report-<kit>-<profile>-<UTC>-<6 hex>.tar.gz` into the reports
//! directory, and with `--logs` adds the logs a report needs after the summary, redacted.
//! Nothing leaves the device: the tester sends the archive or the text themselves.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::sync::Arc;
use std::time::Duration;

use bathys_doctor::{BinaryConfig, DoctorConfig, DoctorError, Env, RunOptions, ZbusBus};
use serde_json::{json, Value};

use crate::args::Args;
use crate::client::Client;
use crate::cmd::{paths, prompt_fd, prompt_out, runtime};
use crate::text::esc;
use crate::{Done, Fail, EXIT_FAILED, EXIT_REFUSED, EXIT_USAGE};

fn fail(e: DoctorError) -> Fail {
    let code = match e {
        DoctorError::Usage(_) => EXIT_USAGE,
        DoctorError::Root => EXIT_REFUSED,
        _ => EXIT_FAILED,
    };
    Fail::new(code, e.to_string())
}

fn yes_no(out: &mut dyn Write, q: &str) -> bool {
    let _ = write!(out, "{q} [y/N] ");
    let _ = out.flush();
    let mut l = String::new();
    let _ = std::io::stdin().lock().read_line(&mut l);
    matches!(l.trim(), "y" | "Y" | "yes")
}

/// hostd's view: reachable, `layers.l2` (from hostd, else from `state.json`) and its `health`.
fn hostd_view(paths: &bathys_proto::Paths) -> (bool, Option<bool>, Option<Value>) {
    let from_hostd = runtime().ok().and_then(|rt| {
        rt.block_on(async {
            let mut c =
                tokio::time::timeout(Duration::from_secs(3), Client::connect(&paths.socket_path())).await.ok()?.ok()?;
            let s = c.call(bathys_proto::api::op_names::SETTINGS_GET, json!({})).await.ok();
            let h = c.call(bathys_proto::api::op_names::HEALTH, json!({})).await.ok();
            c.close().await;
            Some((s.and_then(|v| v["layers.l2"].as_bool()), h))
        })
    });
    match from_hostd {
        Some((l2, h)) => (true, l2, h),
        None => {
            let l2 = std::fs::read(paths.state_file())
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|v| v["settings"]["layers"]["l2"].as_bool())
                .or((!paths.state_file().exists()).then_some(false));
            (false, l2, None)
        }
    }
}

/// Run the doctor.
pub fn run(a: &Args) -> Result<Done, Fail> {
    if a.words.len() != 1 {
        return Err(Fail::new(
            EXIT_USAGE,
            "usage: bathys doctor [--profile v0|v1|v2] [--consent a,b] [--alias A] [--only ID,ID] [--steps] [--report] [--logs]",
        ));
    }
    a.only(&["profile", "consent", "alias", "only", "steps", "report", "logs"])?;
    let profile = a.opt("profile").unwrap_or("v1").to_owned();
    let consent: BTreeMap<String, bool> =
        a.list("consent").unwrap_or_default().into_iter().map(|c| (c, true)).collect();
    let opts =
        RunOptions { profile: profile.clone(), consent, ids: a.list("only"), alias: a.opt("alias").map(str::to_owned) };
    let paths = paths()?;
    let env = Env::from_process().ok_or_else(|| Fail::new(EXIT_FAILED, "HOME is not set"))?;
    let interactive = crate::consent::interactive(prompt_fd(a));
    let mut out = prompt_out(a);
    let checklist = bathys_doctor::checklist::checklist();
    let _ = writeln!(
        out,
        "bathys doctor (kit {}, profile {profile}) checks whether this device can run Bathysphere.\n\
         It only reads: no hardware changes, no Steam restart, nothing is sent anywhere.\n\
         Personal details are removed before anything is written.",
        checklist.kit_version
    );
    if !a.yes {
        if !interactive {
            return Err(Fail::new(EXIT_REFUSED, "no terminal to ask on; pass --yes to run the doctor"));
        }
        if !yes_no(&mut out, "Start?") {
            return Err(Fail::new(EXIT_REFUSED, "not started"));
        }
    }
    let (hostd_reachable, l2_on, health) = hostd_view(&paths);
    let binaries = BinaryConfig {
        sandbox_exec: paths.bin("bathys-sandbox"),
        runtime_wasm: paths.runtime_wasm.clone(),
        module_cache: paths.cache_dir.join("modules"),
        prefix: paths.prefix.clone(),
        state_dir: paths.state_dir.clone(),
        cold_start_samples: 10,
        sandbox: profile != "v0",
        cgroup_scope: true,
        cdp: ("127.0.0.1".into(), 8080),
        l2_on,
        x_display: None,
        hostd_reachable: Some(hostd_reachable),
    };
    let bus = Arc::new(ZbusBus::connect(None, None, true, true));
    let cfg = DoctorConfig {
        env: env.clone(),
        bus,
        binaries,
        reports_dir: paths.reports_dir.clone(),
        allow_root: a.allow_root,
    };
    let _ = writeln!(out, "Checking...");
    let _ = out.flush();
    let mut col = bathys_doctor::collect(&cfg, &opts).map_err(fail)?;
    let steps = col.guided_steps();
    if a.flag("steps") {
        if !interactive {
            return Err(Fail::new(EXIT_USAGE, "--steps needs a terminal to answer on"));
        }
        let _ = writeln!(out, "\n{} guided steps. Press Enter to skip one.", steps.len());
        for (i, g) in steps.iter().enumerate() {
            let _ = writeln!(
                out,
                "\n[{}/{}] {} ({})\n{}",
                i + 1,
                steps.len(),
                esc(&g.question),
                esc(&g.item),
                esc(&g.step.say)
            );
            for (k, o) in g.step.options.iter().enumerate() {
                let _ = writeln!(out, "  {}) {}", k + 1, esc(&o.label));
            }
            let _ = write!(out, "Answer (number, Enter skips): ");
            let _ = out.flush();
            let mut l = String::new();
            if std::io::stdin().lock().read_line(&mut l).unwrap_or(0) == 0 {
                break;
            }
            let Some(o) =
                l.trim().parse::<usize>().ok().and_then(|k| k.checked_sub(1)).and_then(|k| g.step.options.get(k))
            else {
                continue;
            };
            let _ = write!(out, "Note (optional, no names or addresses): ");
            let _ = out.flush();
            let mut note = String::new();
            let _ = std::io::stdin().lock().read_line(&mut note);
            col.answer(&g.step.id, &o.value, note.trim()).map_err(fail)?;
        }
    }
    let answered = col.answers.len();
    let run = col.finish().map_err(fail)?;
    let mut text = run.summary.clone();
    if !a.flag("steps") && !steps.is_empty() {
        text.push_str(&format!(
            "\n== Guided steps ({}) ==\nThese need you; `bathys doctor --steps` asks them one by one.\n",
            steps.len()
        ));
        for g in &steps {
            text.push_str(&format!("- {} [{}]: {}\n", esc(&g.item), esc(&g.step.id), esc(&g.step.say)));
        }
    }
    let mut archive = Value::Null;
    if a.flag("report") {
        let write = a.yes || {
            let _ = out.write_all(text.as_bytes());
            text.clear();
            let _ = writeln!(out, "\nThe report goes to {} as {}.", run.reports_dir().display(), run.archive_name);
            yes_no(&mut out, "Write it?")
        };
        if write {
            let path = run.write_archive().map_err(fail)?;
            let bytes = std::fs::read(&path).map_err(|e| Fail::new(EXIT_FAILED, format!("{}: {e}", path.display())))?;
            let sha = bathys_doctor::archive::sha256_hex(&bytes);
            text.push_str(&format!(
                "\nReport written: {}\nSHA-256: {sha}\nSize: {} bytes\nLook inside before you send it (it is a normal .tar.gz). Nothing was sent anywhere.\n",
                path.display(),
                bytes.len()
            ));
            archive = json!({"path": path, "sha256": sha, "bytes": bytes.len()});
        } else {
            text.push_str("\nNo report written.\n");
        }
    }
    let logs = a.flag("logs").then(|| {
        let games = run.report.consent.get("includeGameNames").copied().unwrap_or(false);
        bathys_doctor::logs::logs(&env, &paths.logs_dir(), health, games)
    });
    text.push_str(logs.as_deref().unwrap_or_default());
    let report: Value = serde_json::from_str(&run.report_json()).unwrap_or(Value::Null);
    let guided: Vec<Value> =
        steps.iter().map(|g| json!({"item": g.item, "step": g.step.id, "say": g.step.say})).collect();
    Ok(Done {
        text,
        json: json!({"report": report, "archive": archive, "answered": answered, "guidedSteps": guided, "redaction": run.redaction, "logs": logs}),
    })
}
