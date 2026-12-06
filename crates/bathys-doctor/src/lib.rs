// SPDX-License-Identifier: GPL-2.0-or-later
//! Bathysphere's device probes (SPEC §10.1) for `bathys doctor` and the tester kits.
//!
//! - [`facts`]: everything kit v0's `bathys-probe.sh` reads, in Rust, plus the Phase H reads of
//!   §10.1 (logind seat0, `id`, xe, platform-profile handlers, `intel_pstate`, SMT, SoC slider,
//!   `oxp_ec`, file modes and groups, power-profiles-daemon, the Hw1 provider,
//!   thermald/tuned/intel_lpmd).
//! - [`binaries`]: the kit v1 probes that need Bathysphere's binaries: the sandbox escape
//!   selftest under a per-run token, runtime cold start and memory, the plugin scope's
//!   `MemoryMax`, image decode time in the media worker, CDP reachability (only while L2 is on),
//!   gamescope's atoms and action binding, the Home shortcut, the install, hostd.
//! - [`checklist`]: the shipped `bathys-tester-checklist/1` and its guided manual steps.
//! - [`results`]: checklist results from the above.
//! - [`redact`]: kit v0's privacy pass over every file of the archive; then [`privacy_problems`]
//!   checks the result again and the archive is refused if anything is left (fail closed).
//! - [`archive`]: `bathys-report-<kit>-<profile>-<UTC>-<6 hex>.tar.gz` (≤ 25 MiB).
//! - [`logs`]: `bathys doctor --logs`, the logs a device report needs, through the same privacy pass.
//!
//! Flow: [`collect`] runs the probes ([`DoctorConfig`], [`RunOptions`]) and returns a
//! [`Collected`]; the caller may then ask the guided steps and add answers; then
//! [`Collected::finish`] redacts, builds `report.json` (`bathys-doctor-report/1`) and the other
//! files, and [`DoctorRun::write_archive`] writes the archive. Nothing is uploaded. [`collect`]
//! blocks and runs its own async runtimes: call it outside any tokio runtime.
//!
//! The doctor only reads: no setting is changed, nothing is started, stopped or restarted, no
//! D-Bus service is woken (the bus daemon is asked `NameHasOwner` first and calls carry
//! `NO_AUTO_START`), no hardware is written (only hostd calls hardware backends, SPEC §1), and
//! no port is connected to except Steam's DevTools endpoint on loopback while L2 is on.

#![warn(missing_docs)]

pub mod archive;
pub mod binaries;
pub mod bus;
pub mod checklist;
pub mod env;
pub mod facts;
pub mod fsx;
pub mod install_manifest;
pub mod logs;
pub mod redact;
pub mod results;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use bathys_proto::doctor::{
    CheckStatus, Checklist, DoctorReport, ItemKind, ReportAnswer, ReportDevice, ReportDisplay, ReportDmi, ReportKit,
    ReportMeasurement, ReportOs, ReportResult, ReportRun, ReportSteam, ReportTester, RunMode, REPORT_SCHEMA,
};
use serde_json::{json, Value};

pub use binaries::{BinaryConfig, Measurement, Probe};
pub use bus::{Bus, BusKind, FakeBus, ZbusBus};
pub use env::{Env, Runner, ScriptedRunner, SystemRunner};
pub use facts::Facts;

/// Why a run could not produce a report.
#[derive(Debug, thiserror::Error)]
pub enum DoctorError {
    /// Bad options (unknown profile, consent flag or item).
    #[error("{0}")]
    Usage(String),
    /// The doctor refuses to run as root (SPEC §1: nothing runs as root).
    #[error("bathys doctor runs as your normal user, never as root")]
    Root,
    /// The privacy check found something the redaction pass left; nothing was written.
    #[error("the privacy check found personal data the redaction missed, so nothing was written: {0:?}")]
    Privacy(Vec<String>),
    /// The report does not match bathys-doctor-report/1.
    #[error("the report does not match bathys-doctor-report/1: {0:?}")]
    Invalid(Vec<String>),
    /// Writing the archive failed.
    #[error(transparent)]
    Archive(#[from] archive::ArchiveError),
}

/// Everything the doctor needs from its caller.
#[derive(Clone)]
pub struct DoctorConfig {
    /// The system to look at.
    pub env: Env,
    /// D-Bus (read only).
    pub bus: Arc<dyn Bus>,
    /// Binaries and the probes that use them.
    pub binaries: BinaryConfig,
    /// The reports directory (`~/bathysphere-reports` or `$BATHYS_HOME/reports`).
    pub reports_dir: PathBuf,
    /// Allow running as uid 0 (tests in containers only).
    pub allow_root: bool,
}

/// What to run.
#[derive(Debug, Clone)]
pub struct RunOptions {
    /// Kit profile (`v0`, `v1`, `v2`).
    pub profile: String,
    /// Consent flags given (others are off).
    pub consent: BTreeMap<String, bool>,
    /// Only these items (default: the profile's).
    pub ids: Option<Vec<String>>,
    /// The tester's alias (default a random `T-XXXX`).
    pub alias: Option<String>,
}

/// The probes have run; answers may still be added.
pub struct Collected {
    checklist: Checklist,
    opts: RunOptions,
    consent: BTreeMap<String, bool>,
    alias: String,
    env: Env,
    reports_dir: PathBuf,
    /// The facts (not redacted yet).
    pub facts: Facts,
    /// Results (not redacted yet).
    pub results: Vec<ReportResult>,
    /// Measurements.
    pub measurements: Vec<Measurement>,
    /// Answers to guided steps.
    pub answers: Vec<ReportAnswer>,
    started: SystemTime,
    log: Vec<Value>,
}

/// A finished, redacted run.
#[derive(Debug, Clone)]
pub struct DoctorRun {
    /// `report.json` (redacted, checked).
    pub report: DoctorReport,
    /// Files for the archive (relative path, bytes), all redacted.
    pub files: Vec<(String, Vec<u8>)>,
    /// `summary.txt`.
    pub summary: String,
    /// Redaction counts per category.
    pub redaction: BTreeMap<String, u64>,
    /// The archive file name.
    pub archive_name: String,
    reports_dir: PathBuf,
    mtime: u64,
}

/// `YYYY-MM-DDTHH:MM:SSZ` and `YYYYMMDDTHHMMSSZ` for a time.
pub fn utc(t: SystemTime) -> (String, String) {
    let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (hh, mm, ss) = (rem / 3600, rem % 3600 / 60, rem % 60);
    (format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z"), format!("{y:04}{m:02}{d:02}T{hh:02}{mm:02}{ss:02}Z"))
}

/// `n` random bytes as lowercase hex (from `/dev/urandom`).
pub fn random_hex(n: usize) -> String {
    let mut b = vec![0u8; n];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut b);
    }
    hex::encode(b)
}

/// `kit.commit`: the first 12 hex digits of `BATHYS_COMMIT` at build time (installer/release
/// passes exactly those), else `null`.
pub fn kit_commit() -> Option<String> {
    commit_id(option_env!("BATHYS_COMMIT"))
}

/// Hex digits of `kit.commit` (the form installer/release writes).
pub const KIT_COMMIT_LEN: usize = 12;

/// `kit.commit` for a build's commit id (7 to 40 lowercase hex digits): its first
/// [`KIT_COMMIT_LEN`] digits; anything else gives `None`.
pub fn commit_id(raw: Option<&str>) -> Option<String> {
    raw.filter(|c| (7..=40).contains(&c.len()) && c.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        .map(|c| c[..c.len().min(KIT_COMMIT_LEN)].to_owned())
}

/// Redact `report.json`. `kit.commit` is kept as built: it is only hex digits (the report's own
/// rules check that), and the `[hex]` rule would take a long one for a secret and break the report.
fn redact_report(red: &mut redact::Redactor, rv: &mut Value) {
    let commit = rv.pointer("/kit/commit").cloned();
    red.json(rv);
    if let (Some(c), Some(slot)) = (commit, rv.pointer_mut("/kit/commit")) {
        *slot = c;
    }
}

/// Run the probes of `opts.profile`.
pub fn collect(cfg: &DoctorConfig, opts: &RunOptions) -> Result<Collected, DoctorError> {
    if cfg.env.uid == 0 && !cfg.allow_root {
        return Err(DoctorError::Root);
    }
    let checklist = checklist::checklist();
    if !checklist.profiles.contains_key(&opts.profile) {
        let known: Vec<&str> = checklist.profiles.keys().map(String::as_str).collect();
        return Err(DoctorError::Usage(format!("unknown profile `{}` ({})", opts.profile, known.join(", "))));
    }
    let consent = checklist.resolve_consent(&opts.consent).map_err(|e| DoctorError::Usage(e.message))?;
    if let Some(ids) = &opts.ids {
        if let Some(bad) = ids.iter().find(|i| !checklist.items.iter().any(|it| &it.id == *i)) {
            return Err(DoctorError::Usage(format!("unknown checklist item `{bad}`")));
        }
    }
    let alias = match &opts.alias {
        Some(a)
            if !a.is_empty()
                && a.len() <= 32
                && a.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) =>
        {
            a.clone()
        }
        Some(_) => return Err(DoctorError::Usage("the alias is 1 to 32 of A-Z a-z 0-9 . _ -".into())),
        None => format!("T-{}", random_hex(2).to_uppercase()),
    };
    let started = SystemTime::now();
    let mut log = Vec::new();
    let facts = facts::collect(&cfg.env, cfg.bus.as_ref());
    for (id, ms) in &facts.timings {
        log.push(json!({"probe": id, "ms": ms}));
    }
    let items: Vec<_> = checklist
        .profile(&opts.profile)
        .filter(|i| opts.ids.as_ref().is_none_or(|ids| ids.contains(&i.id)))
        .cloned()
        .collect();
    let wants = |id: &str| {
        items.iter().any(|i| {
            i.id == id
                && i.kind != ItemKind::Excluded
                && checklist::applies_to(i, &facts.s.profile)
                && i.consent.iter().all(|c| consent.get(c).copied().unwrap_or(false))
        })
    };
    let mut probes: BTreeMap<String, Probe> = BTreeMap::new();
    let mut measurements = Vec::new();
    let include_games = consent.get("includeGameNames").copied().unwrap_or(false);
    let b = &cfg.binaries;
    let mut record = |name: &str, p: Probe, log: &mut Vec<Value>| {
        log.push(json!({"probe": name, "status": p.status.as_str(), "ms": p.ms}));
        probes.insert(name.to_owned(), p);
    };
    if wants("HS1") {
        record("hostd", binaries::hostd(b, &facts), &mut log);
    }
    if wants("K1") {
        record("install", binaries::install(b, &cfg.env, &facts), &mut log);
    }
    if wants("HS5") && b.sandbox {
        record("selftest", binaries::sandbox_selftest(b), &mut log);
    }
    if wants("HS7") && b.sandbox {
        let (p, m) = binaries::cold_start(b);
        measurements.extend(m);
        record("coldStart", p, &mut log);
    }
    if wants("HS8") && b.sandbox {
        record("memoryMax", binaries::memory_max(b), &mut log);
    }
    if wants("HS9") && b.sandbox {
        let (p, m) = binaries::media_timing(b);
        measurements.extend(m);
        record("mediaTiming", p, &mut log);
    }
    if wants("L0-5") || wants("L1-5") {
        record("gamescope", binaries::gamescope(b, &cfg.env, &facts, include_games), &mut log);
    }
    if wants("L1-13") {
        record("home", binaries::home_shortcut(b, &cfg.env), &mut log);
    }
    if wants("L2-1") {
        record("cdp", binaries::cdp(b, &facts), &mut log);
    }
    if wants("SO5") {
        record("homeMemory", binaries::home_memory(&cfg.env), &mut log);
    }
    let inputs = results::Inputs { facts: &facts, probes: &probes, consent: &consent };
    let results: Vec<ReportResult> = items.iter().filter_map(|i| results::result_for(i, &inputs, "r1")).collect();
    // Which commands ran (program and first argument only).
    let cmds: Vec<String> =
        cfg.env.runner.calls().iter().map(|c| c.iter().take(2).cloned().collect::<Vec<_>>().join(" ")).collect();
    log.push(json!({"commands": cmds}));
    Ok(Collected {
        checklist,
        opts: opts.clone(),
        consent,
        alias,
        env: cfg.env.clone(),
        reports_dir: cfg.reports_dir.clone(),
        facts,
        results,
        measurements,
        answers: Vec::new(),
        started,
        log,
    })
}

/// Privacy findings in a report-like JSON document: bathys-proto's
/// [`bathys_proto::doctor::privacy_issues`] (§10.1), unchanged.
pub fn privacy_problems(v: &Value, include_game_names: bool) -> Vec<String> {
    bathys_proto::doctor::privacy_issues(v, include_game_names)
}

impl Collected {
    /// The checklist used.
    pub fn checklist(&self) -> &Checklist {
        &self.checklist
    }

    /// The resolved consent.
    pub fn consent(&self) -> &BTreeMap<String, bool> {
        &self.consent
    }

    /// The device profile (`deck-stock`, `cachyos-oxp3`, …).
    pub fn device_profile(&self) -> &str {
        &self.facts.s.profile
    }

    /// The guided steps of this run's kit for this device (consented items only).
    pub fn guided_steps(&self) -> Vec<checklist::GuidedStep> {
        checklist::guided_steps(&self.checklist, &self.opts.profile, &self.consent, &self.facts.s.profile, false)
    }

    /// Record an answer (checked against the step's options).
    pub fn answer(&mut self, step: &str, answer: &str, note: &str) -> Result<(), DoctorError> {
        let s = self.checklist.step(step).ok_or_else(|| DoctorError::Usage(format!("unknown step `{step}`")))?;
        if !s.options.iter().any(|o| o.value == answer) {
            return Err(DoctorError::Usage(format!("`{answer}` is not an option of `{step}`")));
        }
        let note: String =
            note.chars().filter(|c| !c.is_control()).take(bathys_proto::doctor::MAX_NOTE_CHARS).collect();
        self.answers.retain(|a| a.step != step);
        self.answers.push(ReportAnswer {
            step: step.to_owned(),
            answer: answer.to_owned(),
            note,
            at: utc(SystemTime::now()).0,
        });
        Ok(())
    }

    /// Redact everything, build and check `report.json`, and the other files. Fails closed: when
    /// the privacy check finds anything after redaction, nothing is returned.
    pub fn finish(self) -> Result<DoctorRun, DoctorError> {
        let s = &self.facts.s;
        let mut red = redact::Redactor::for_env(&self.env);
        let include_games = self.consent.get("includeGameNames").copied().unwrap_or(false);
        let mode = if s.mode == "game" { RunMode::Gamemode } else { RunMode::Desktop };
        let bundler = match s.bundler.as_str() {
            "webpack" => Some(bathys_proto::api::Bundler::Webpack),
            "vite" => Some(bathys_proto::api::Bundler::Vite),
            _ => None,
        };
        let mut measurements = Vec::new();
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        for m in &self.measurements {
            measurements.push(ReportMeasurement {
                id: m.id.clone(),
                file: format!("measurements/{}", m.file),
                p50: m.pct(50.0),
                p95: m.pct(95.0),
                p99: m.pct(99.0),
                unit: m.unit.clone(),
            });
            files.push((format!("measurements/{}", m.file), m.csv().into_bytes()));
        }
        let report = DoctorReport {
            schema: REPORT_SCHEMA.into(),
            kit: ReportKit { version: self.checklist.kit_version.clone(), commit: kit_commit() },
            tester: ReportTester { profile: self.opts.profile.clone(), alias: self.alias.clone() },
            consent: self.consent.clone(),
            device: ReportDevice {
                dmi: ReportDmi {
                    vendor: s.dmi_vendor.clone(),
                    product: s.dmi_product.clone(),
                    board: s.dmi_board.clone(),
                },
                os: ReportOs {
                    id: s.os_id.clone(),
                    version_id: s.os_version_id.clone(),
                    build_id: s.os_build_id.clone(),
                    variant_id: s.os_variant_id.clone(),
                },
                kernel: s.kernel.clone().unwrap_or_default(),
                packages: s.packages.clone(),
                steam: ReportSteam { client_build: s.clstamp.clone(), bundler },
                decky: s.decky,
                display: ReportDisplay { width: s.display.map(|d| d.0), height: s.display.map(|d| d.1) },
            },
            runs: vec![ReportRun { id: "r1".into(), mode }],
            results: self.results.clone(),
            answers: self.answers.clone(),
            measurements,
        };
        let mut rv = serde_json::to_value(&report).map_err(|e| DoctorError::Invalid(vec![e.to_string()]))?;
        redact_report(&mut red, &mut rv);
        let report: DoctorReport =
            serde_json::from_value(rv.clone()).map_err(|e| DoctorError::Invalid(vec![e.to_string()]))?;
        let issues = report.issues();
        if !issues.is_empty() {
            return Err(DoctorError::Invalid(issues));
        }
        let mut facts_v = Value::Object(self.facts.data.clone());
        red.json(&mut facts_v);
        let mut log_lines = String::new();
        for l in &self.log {
            let mut l = l.clone();
            red.json(&mut l);
            log_lines.push_str(&l.to_string());
            log_lines.push('\n');
        }
        let summary = red.text(&summary_text(&report, &self.facts, &self.checklist));
        let mut consent_v = json!({"flags": self.consent, "given": self.opts.consent, "at": utc(self.started).0});
        red.json(&mut consent_v);
        let mut problems = privacy_problems(&rv, include_games);
        problems.extend(privacy_problems(&facts_v, include_games).into_iter().map(|p| format!("logs/facts.json {p}")));
        if !problems.is_empty() {
            return Err(DoctorError::Privacy(problems));
        }
        let redaction = red.summary();
        let pretty = |v: &Value| format!("{}\n", serde_json::to_string_pretty(v).unwrap_or_default()).into_bytes();
        let mut all = vec![
            ("report.json".to_owned(), pretty(&rv)),
            ("summary.txt".to_owned(), summary.clone().into_bytes()),
            ("consent.json".to_owned(), pretty(&consent_v)),
            ("redaction.json".to_owned(), pretty(&json!(redaction))),
            ("logs/facts.json".to_owned(), pretty(&facts_v)),
            ("logs/doctor.jsonl".to_owned(), log_lines.into_bytes()),
        ];
        all.extend(files);
        let (_, basic) = utc(self.started);
        let archive_name = bathys_proto::doctor::report_file_name(
            &self.checklist.kit_version,
            &self.opts.profile,
            &basic,
            &random_hex(3),
        );
        Ok(DoctorRun {
            report,
            files: all,
            summary,
            redaction,
            archive_name,
            reports_dir: self.reports_dir,
            mtime: self.started.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
        })
    }
}

impl DoctorRun {
    /// `report.json` text.
    pub fn report_json(&self) -> String {
        self.file("report.json").unwrap_or_default()
    }

    /// One archive file as text.
    pub fn file(&self, name: &str) -> Option<String> {
        self.files.iter().find(|f| f.0 == name).map(|f| String::from_utf8_lossy(&f.1).into_owned())
    }

    /// The archive bytes.
    pub fn archive_bytes(&self) -> Result<Vec<u8>, DoctorError> {
        let top = self.archive_name.trim_end_matches(".tar.gz");
        Ok(archive::build(top, &self.files, self.mtime)?)
    }

    /// Write the archive into the reports directory; returns its path.
    pub fn write_archive(&self) -> Result<PathBuf, DoctorError> {
        let bytes = self.archive_bytes()?;
        Ok(archive::write(&self.reports_dir, &self.archive_name, &bytes)?)
    }

    /// Where the archive goes.
    pub fn reports_dir(&self) -> &Path {
        &self.reports_dir
    }
}

fn summary_text(r: &DoctorReport, f: &Facts, c: &Checklist) -> String {
    let s = &f.s;
    let mut t = String::new();
    t.push_str(&format!(
        "Bathysphere doctor, kit {} (profile {}), report schema {REPORT_SCHEMA}\n",
        r.kit.version, r.tester.profile
    ));
    t.push_str("Every value below was read from this device. Personal details (names, Steam IDs, network\naddresses, serial numbers, your user name) are left out or replaced with [brackets].\n\n");
    t.push_str("== Summary ==\n");
    t.push_str(&format!("Device:            {} (profile {})\n", s.device, s.profile));
    t.push_str(&format!("System:            {}, kernel version {}\n", s.os_label, s.kernel.as_deref().unwrap_or("?")));
    t.push_str(&format!("Mode right now:    {}\n", s.mode));
    t.push_str(&format!(
        "Plugin sandbox:    {} (Landlock {}, bubblewrap test {}, seccomp {})\n",
        s.sandbox,
        s.landlock_abi.map_or(s.landlock_status.clone(), |a| format!("ABI {a}")),
        s.bwrap_all,
        s.seccomp
    ));
    t.push_str(&format!("User services:     systemd --user {}\n", s.systemd_user));
    t.push_str(&format!("gamescope version: {}\n", s.gamescope_version.as_deref().unwrap_or("not found")));
    t.push_str(&format!("SteamOS Manager:   running: {}, TDP slider interface: {}\n", s.som_running, s.tdp_limit1));
    t.push_str(&format!(
        "Steam:             {}, channel {}, interface bundler {}\n",
        s.steam_kind.as_deref().unwrap_or("not found"),
        s.steam_branch.as_deref().unwrap_or("?"),
        s.bundler
    ));
    t.push_str(&format!(
        "Debug switch:      {} (likely from: {}), port 8080: {}\n",
        s.debug_flag, s.debug_flag_creator, s.port8080
    ));
    t.push_str(&format!("Decky Loader:      {}\n", s.decky));
    t.push_str(&format!(
        "Self-repair count: {} (0 is normal)\n",
        s.tracker_lines.map_or("?".into(), |l| l.to_string())
    ));
    t.push_str(&format!("Free space:        {} MiB\n", s.home_free_mib.map_or("?".into(), |m| m.to_string())));
    if !f.notes.is_empty() {
        t.push_str("\nNotes:\n");
        for n in &f.notes {
            t.push_str(&format!("  - {n}\n"));
        }
    }
    t.push_str("\n== Results ==\n");
    for res in &r.results {
        let q = c.items.iter().find(|i| i.id == res.id).map(|i| i.question.as_str()).unwrap_or("");
        let q: String = q.chars().take(90).collect();
        t.push_str(&format!("[{:8}] {:6} {q}\n             {}\n", res.status.as_str(), res.id, res.observed));
    }
    if !r.answers.is_empty() {
        t.push_str("\n== Your answers ==\n");
        for a in &r.answers {
            t.push_str(&format!(
                "{}: {}{}\n",
                a.step,
                a.answer,
                if a.note.is_empty() { String::new() } else { format!(" ({})", a.note) }
            ));
        }
    }
    for m in &r.measurements {
        t.push_str(&format!(
            "\nMeasurement {}: p50 {:.1} {u}, p95 {:.1} {u}, p99 {:.1} {u}\n",
            m.id,
            m.p50,
            m.p95,
            m.p99,
            u = m.unit
        ));
    }
    let counts: Vec<String> = CheckStatus::ALL
        .iter()
        .map(|st| (st.as_str(), r.results.iter().filter(|x| x.status == *st).count()))
        .filter(|(_, n)| *n > 0)
        .map(|(k, n)| format!("{n} {k}"))
        .collect();
    t.push_str(&format!("\nTotals: {}\n", counts.join(", ")));
    t.push_str("Nothing is uploaded. Send the archive yourself, privately (a direct message or e-mail).\n");
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_format() {
        let t = UNIX_EPOCH + std::time::Duration::from_secs(1_795_860_000);
        let (a, b) = utc(t);
        assert!(bathys_proto::doctor::is_utc_time(&a), "{a}");
        assert_eq!(a, "2026-11-28T10:00:00Z");
        assert_eq!(b, "20261128T100000Z");
        assert_eq!(utc(UNIX_EPOCH).0, "1970-01-01T00:00:00Z");
        assert_eq!(utc(UNIX_EPOCH + std::time::Duration::from_secs(951_782_400)).0, "2000-02-29T00:00:00Z");
    }

    #[test]
    fn kit_commit_survives_the_privacy_pass() {
        let full = "0123456789abcdef0123456789abcdef01234567";
        assert_eq!(commit_id(Some(full)).as_deref(), Some("0123456789ab"));
        assert_eq!(commit_id(Some("0123456789ab")).as_deref(), Some("0123456789ab"));
        assert_eq!(commit_id(Some("abc1234")).as_deref(), Some("abc1234"));
        for bad in ["ABCDEF1234", "abc12", "0123456789abcdef0123456789abcdef012345678", "g123456789", ""] {
            assert_eq!(commit_id(Some(bad)), None, "{bad}");
        }
        assert_eq!(commit_id(None), None);
        if let Some(c) = kit_commit() {
            assert!(c.len() <= KIT_COMMIT_LEN);
        }
        // Even a full commit id (32+ hex digits, which the [hex] rule replaces elsewhere) stays a
        // valid kit.commit, so `bathys doctor --report` still writes a report.
        let mut rv = json!({
            "schema": REPORT_SCHEMA, "kit": {"version": "0.1.0-tester", "commit": full},
            "tester": {"profile": "v1", "alias": "T-1"}, "consent": {},
            "device": {"dmi": {"vendor": null, "product": null, "board": null}, "os": {"id": null, "versionId": null, "buildId": null, "variantId": null},
                       "kernel": "", "packages": {}, "steam": {"clientBuild": null, "bundler": null}, "decky": false, "display": {"width": null, "height": null}},
            "runs": [{"id": "r1", "mode": "desktop"}],
            "results": [{"id": "K0", "run": "r1", "status": "pass", "expected": "", "observed": full, "data": {}, "ms": 0}],
            "answers": [], "measurements": []
        });
        redact_report(&mut redact::Redactor::with_words(&[]), &mut rv);
        assert_eq!(rv["kit"]["commit"], full);
        assert_eq!(rv["results"][0]["observed"], "[hex]", "only kit.commit is kept");
        let report: DoctorReport = serde_json::from_value(rv.clone()).unwrap();
        assert_eq!(report.issues(), Vec::<String>::new());
        assert_eq!(privacy_problems(&rv, false), Vec::<String>::new());
    }

    #[test]
    fn version_numbers_are_not_addresses() {
        // Versions where §10.1 says they are versions; the private ranges never.
        let v = json!({"device": {"packages": {"gamescope": "3.16.30.2-2"}, "kernel": "6.1.2.3"}, "gamescope": {"version": "3.16.30.2"}, "results": [{"data": {"note": "seen 10.1.2.3"}}]});
        let p = privacy_problems(&v, false);
        assert_eq!(p.len(), 1, "{p:?}");
        assert!(p[0].contains("10.1.2.3"));
        // No key filter of the doctor's own hides an address any more.
        let v = json!({"version": "192.168.1.20", "gamescopeVersion": "10.0.0.7", "kernelHost": "172.16.4.4", "device": {"packages": {"x": "192.168.0.9"}}, "clientBuild": "8.8.4.4"});
        let p = privacy_problems(&v, false);
        assert_eq!(p.len(), 4, "{p:?}");
        for ip in ["192.168.1.20", "10.0.0.7", "172.16.4.4", "192.168.0.9"] {
            assert!(p.iter().any(|x| x.ends_with(ip)), "{ip} in {p:?}");
        }
    }
}
