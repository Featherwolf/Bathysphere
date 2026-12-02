// SPDX-License-Identifier: MIT
//! Device tests (§10, §10.1): the tester checklist (`bathys-tester-checklist/1`), the doctor report
//! (`bathys-doctor-report/1`) and the `doctor.*` hostd API shapes (§8.2).
//!
//! §10.1 fixes the report's shape; the checklist's shape is only fixed in the parts the API uses
//! (`consentFlags`, human steps with 1–8 options, the seven statuses) and profiles as filters over
//! items. [`Checklist`] adds the minimum around them (items with a kind, profiles and consent
//! flags) and [`Checklist::issues`] the referential rules.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{Bundler, Check};
use crate::rpc::RpcError;

/// Schema id of the tester checklist.
pub const CHECKLIST_SCHEMA: &str = "bathys-tester-checklist/1";
/// Schema id of the doctor report.
pub const REPORT_SCHEMA: &str = "bathys-doctor-report/1";
/// The report archive is at most 25 MiB.
pub const MAX_ARCHIVE_BYTES: u64 = 25 * 1024 * 1024;
/// A human step has 1–8 options.
pub const MAX_STEP_OPTIONS: usize = 8;
/// `doctor.answer.note` is at most 1,000 chars.
pub const MAX_NOTE_CHARS: usize = 1000;
/// Consent flags every checklist has (§8.2 `doctor.run`).
pub const REQUIRED_CONSENT_FLAGS: [&str; 6] = ["includeGameNames", "screenshots", "hardwareWrites", "steamRestart", "l2", "l3"];
/// The staged kits (§10.1), each a profile over the checklist.
pub const KITS: [&str; 3] = ["v0", "v1", "v2"];

/// A check's status (§10.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    /// Passed.
    Pass,
    /// Failed.
    Fail,
    /// Passed with a warning.
    Warn,
    /// Skipped (by the tester, or a consent flag was off).
    Skip,
    /// Not applicable on this device.
    Na,
    /// The probe itself failed.
    Error,
    /// Not run on tester devices (§10.1 "Never on a tester's device").
    Excluded,
}

impl CheckStatus {
    /// Every status, in §10.1 order.
    pub const ALL: [CheckStatus; 7] = [
        CheckStatus::Pass,
        CheckStatus::Fail,
        CheckStatus::Warn,
        CheckStatus::Skip,
        CheckStatus::Na,
        CheckStatus::Error,
        CheckStatus::Excluded,
    ];

    /// Wire name.
    pub const fn as_str(self) -> &'static str {
        match self {
            CheckStatus::Pass => "pass",
            CheckStatus::Fail => "fail",
            CheckStatus::Warn => "warn",
            CheckStatus::Skip => "skip",
            CheckStatus::Na => "na",
            CheckStatus::Error => "error",
            CheckStatus::Excluded => "excluded",
        }
    }
}

fn is_id(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn is_text(s: &str, max_chars: usize) -> bool {
    !s.trim().is_empty() && s.chars().count() <= max_chars && !crate::rules::has_control(s)
}

// ---------------------------------------------------------------------------------------------
// Checklist
// ---------------------------------------------------------------------------------------------

/// A consent flag of the checklist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConsentFlag {
    /// Flag name (a key of `doctor.run.consent` and of the report's `consent`).
    pub id: String,
    /// What the tester agrees to, in plain words.
    pub title: String,
    /// The value when the tester did not answer (normally `false`).
    pub default: bool,
    /// How to undo it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<String>,
}

/// A profile: one of the staged kits, a filter over the checklist items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    /// Title.
    pub title: String,
    /// About how long it takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
}

/// How an item runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ItemKind {
    /// `bathys doctor` runs it with no human step.
    #[serde(rename = "auto")]
    Auto,
    /// A human does something and answers.
    #[serde(rename = "guided")]
    Guided,
    /// doctor measures while the human does the steps.
    #[serde(rename = "auto+guided")]
    AutoGuided,
    /// Never run on a tester's device (reported as `excluded`).
    #[serde(rename = "excluded")]
    Excluded,
}

/// One option of a human step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepOption {
    /// The value `doctor.answer.answer` carries.
    pub value: String,
    /// What the button says.
    pub label: String,
}

/// A human step (`doctor.status.step`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HumanStep {
    /// Step id (unique in the checklist).
    pub id: String,
    /// What to do, in plain words.
    pub say: String,
    /// 1–8 answers.
    pub options: Vec<StepOption>,
}

impl HumanStep {
    fn issues(&self, at: &str, out: &mut Vec<String>) {
        if !is_id(&self.id, 64) {
            out.push(format!("{at}: step id `{}` must be 1–64 of [A-Za-z0-9._-]", self.id));
        }
        if !is_text(&self.say, 1000) {
            out.push(format!("{at}: `say` must be 1–1000 chars of text"));
        }
        if self.options.is_empty() || self.options.len() > MAX_STEP_OPTIONS {
            out.push(format!("{at}: 1–8 options"));
        }
        let mut seen = BTreeSet::new();
        for o in &self.options {
            if !is_id(&o.value, 32) || !seen.insert(o.value.as_str()) {
                out.push(format!("{at}: option values must be unique ids of ≤ 32 chars (`{}`)", o.value));
            }
            if !is_text(&o.label, 40) {
                out.push(format!("{at}: option labels are 1–40 chars"));
            }
        }
    }
}

/// One checklist item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// Item id (results and `doctor.run.ids` name it).
    pub id: String,
    /// The question the item answers.
    pub question: String,
    /// How it runs.
    pub kind: ItemKind,
    /// The profiles (kits) it is part of.
    pub profiles: Vec<String>,
    /// The consent flags it needs (all must be on, else `skip`).
    pub consent: Vec<String>,
    /// Human steps (guided kinds only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<HumanStep>,
    /// What passing means.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pass: Option<String>,
    /// About how long it takes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    /// Probe details for `bathys-doctor` (free-form data, never evaluated).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probe: Option<Value>,
}

/// The tester checklist (`schemas/tester-checklist.schema.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Checklist {
    /// [`CHECKLIST_SCHEMA`].
    pub schema: String,
    /// The kit version.
    pub kit_version: String,
    /// Consent flags.
    pub consent_flags: Vec<ConsentFlag>,
    /// Profiles by id.
    pub profiles: BTreeMap<String, Profile>,
    /// Items.
    pub items: Vec<Item>,
}

/// Why a checklist was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ChecklistError {
    /// Not of the shape.
    #[error("checklist: {0}")]
    Decode(String),
    /// Broken references or limits.
    #[error("checklist: {}", .0.join("; "))]
    Rules(Vec<String>),
}

fn is_version(s: &str) -> bool {
    let (core, pre) = match s.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (s, None),
    };
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|p| !p.is_empty() && p.len() <= 9 && p.bytes().all(|b| b.is_ascii_digit()))
        && pre.is_none_or(|p| is_id(p, 32))
}

impl Checklist {
    /// Decode and check a checklist.
    pub fn parse(json: &str) -> Result<Checklist, ChecklistError> {
        let c: Checklist = serde_json::from_str(json).map_err(|e| ChecklistError::Decode(e.to_string()))?;
        let issues = c.issues();
        if issues.is_empty() {
            Ok(c)
        } else {
            Err(ChecklistError::Rules(issues))
        }
    }

    /// Every rule the checklist breaks.
    pub fn issues(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.schema != CHECKLIST_SCHEMA {
            out.push(format!("schema must be `{CHECKLIST_SCHEMA}`"));
        }
        if !is_version(&self.kit_version) {
            out.push("kitVersion must be MAJOR.MINOR.PATCH[-tag]".into());
        }
        let mut flags = BTreeSet::new();
        for f in &self.consent_flags {
            if !is_id(&f.id, 32) || !flags.insert(f.id.as_str()) {
                out.push(format!("consent flag `{}` must be a unique id", f.id));
            }
            if !is_text(&f.title, 200) {
                out.push(format!("consent flag `{}`: title is 1–200 chars", f.id));
            }
        }
        for r in REQUIRED_CONSENT_FLAGS {
            if !flags.contains(r) {
                out.push(format!("consent flag `{r}` is required"));
            }
        }
        for k in KITS {
            if !self.profiles.contains_key(k) {
                out.push(format!("profile `{k}` is required"));
            }
        }
        for (id, p) in &self.profiles {
            if !is_id(id, 32) || !is_text(&p.title, 200) {
                out.push(format!("profile `{id}`: id is 1–32 of [A-Za-z0-9._-], title 1–200 chars"));
            }
        }
        let mut ids = BTreeSet::new();
        let mut steps = BTreeSet::new();
        for it in &self.items {
            let at = format!("item `{}`", it.id);
            if !is_id(&it.id, 32) || !ids.insert(it.id.as_str()) {
                out.push(format!("{at}: ids are unique, 1–32 of [A-Za-z0-9._-]"));
            }
            if !is_text(&it.question, 500) {
                out.push(format!("{at}: question is 1–500 chars"));
            }
            if it.profiles.is_empty() && it.kind != ItemKind::Excluded {
                out.push(format!("{at}: lists no profile"));
            }
            for p in &it.profiles {
                if !self.profiles.contains_key(p) {
                    out.push(format!("{at}: unknown profile `{p}`"));
                }
            }
            for c in &it.consent {
                if !flags.contains(c.as_str()) {
                    out.push(format!("{at}: unknown consent flag `{c}`"));
                }
            }
            match it.kind {
                ItemKind::Guided | ItemKind::AutoGuided if it.steps.is_empty() => out.push(format!("{at}: a guided item has steps")),
                ItemKind::Auto | ItemKind::Excluded if !it.steps.is_empty() => out.push(format!("{at}: only guided items have steps")),
                _ => {}
            }
            for s in &it.steps {
                s.issues(&at, &mut out);
                if !steps.insert(s.id.as_str()) {
                    out.push(format!("{at}: step id `{}` is not unique", s.id));
                }
            }
        }
        out
    }

    /// The items of a profile (a staged kit).
    pub fn profile<'a>(&'a self, profile: &'a str) -> impl Iterator<Item = &'a Item> + 'a {
        self.items.iter().filter(move |i| i.profiles.iter().any(|p| p == profile))
    }

    /// The step with this id.
    pub fn step(&self, id: &str) -> Option<&HumanStep> {
        self.items.iter().flat_map(|i| &i.steps).find(|s| s.id == id)
    }

    /// The consent a `doctor.run` grants: every checklist flag, the given value or `false` when
    /// absent. An unknown flag → `EINVAL`.
    pub fn resolve_consent(&self, given: &BTreeMap<String, bool>) -> Result<BTreeMap<String, bool>, RpcError> {
        if let Some(k) = given.keys().find(|k| !self.consent_flags.iter().any(|f| &f.id == *k)) {
            return Err(RpcError::invalid(format!("unknown consent flag `{k}`")));
        }
        Ok(self.consent_flags.iter().map(|f| (f.id.clone(), given.get(&f.id).copied().unwrap_or(false))).collect())
    }

    /// Check `doctor.run` params against the checklist (unknown flag or item id → `EINVAL`).
    pub fn check_run(&self, p: &DoctorRunParams) -> Result<(), RpcError> {
        self.resolve_consent(&p.consent)?;
        if let Some(ids) = &p.ids {
            if let Some(id) = ids.iter().find(|id| !self.items.iter().any(|i| &i.id == *id)) {
                return Err(RpcError::invalid(format!("unknown checklist item `{id}`")));
            }
        }
        Ok(())
    }

    /// Check `doctor.answer` params against the step being waited for.
    pub fn check_answer(&self, waiting: &HumanStep, p: &DoctorAnswerParams) -> Result<(), RpcError> {
        if p.step != waiting.id {
            return Err(RpcError::invalid(format!("not waiting for step `{}`", p.step)));
        }
        if !waiting.options.iter().any(|o| o.value == p.answer) {
            return Err(RpcError::invalid("`answer` must be one of the step's option values"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// doctor.* ops
// ---------------------------------------------------------------------------------------------

fn check_run_id(s: &str) -> Result<(), RpcError> {
    if is_id(s, 64) {
        Ok(())
    } else {
        Err(RpcError::invalid("`runId` must be 1–64 of [A-Za-z0-9._-]"))
    }
}

/// `doctor.run` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorRunParams {
    /// Checklist item ids (default: the automatic subset of the chosen profile, hostd's choice).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ids: Option<Vec<String>>,
    /// Consent flags (`{<flag>: bool}`).
    pub consent: BTreeMap<String, bool>,
}

impl Check for DoctorRunParams {
    fn check(&self) -> Result<(), RpcError> {
        if let Some(ids) = &self.ids {
            if ids.is_empty() || ids.len() > 1000 || ids.iter().any(|i| !is_id(i, 32)) {
                return Err(RpcError::invalid("`ids` holds 1–1000 checklist item ids"));
            }
            if ids.iter().collect::<BTreeSet<_>>().len() != ids.len() {
                return Err(RpcError::invalid("`ids` must be unique"));
            }
        }
        if self.consent.len() > 64 || self.consent.keys().any(|k| !is_id(k, 32)) {
            return Err(RpcError::invalid("`consent` keys are consent flag names"));
        }
        Ok(())
    }
}

/// `doctor.run` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DoctorRunResult {
    /// Run id.
    pub run_id: String,
}

/// `doctor.status` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunIdParams {
    /// Run id.
    pub run_id: String,
}

impl Check for RunIdParams {
    fn check(&self) -> Result<(), RpcError> {
        check_run_id(&self.run_id)
    }
}

/// `doctor.status.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunState {
    /// Probing.
    Running,
    /// Waiting for a human step (`step` is set).
    Waiting,
    /// Finished.
    Done,
    /// Stopped by an error.
    Error,
}

/// One entry of `doctor.status.results`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemStatus {
    /// Checklist item id.
    pub id: String,
    /// Status.
    pub status: CheckStatus,
}

/// `doctor.status` result. `step` is present exactly while `state` is `waiting`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorStatus {
    /// State.
    pub state: RunState,
    /// Results so far.
    pub results: Vec<ItemStatus>,
    /// The step being waited for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step: Option<HumanStep>,
}

impl<'de> Deserialize<'de> for DoctorStatus {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Raw {
            state: RunState,
            results: Vec<ItemStatus>,
            #[serde(default)]
            step: Option<HumanStep>,
        }
        let r = Raw::deserialize(d)?;
        if (r.state == RunState::Waiting) != r.step.is_some() {
            return Err(serde::de::Error::custom("`step` is present exactly while `state` is `waiting`"));
        }
        if let Some(s) = &r.step {
            let mut issues = Vec::new();
            s.issues("step", &mut issues);
            if let Some(i) = issues.first() {
                return Err(serde::de::Error::custom(i));
            }
        }
        Ok(DoctorStatus { state: r.state, results: r.results, step: r.step })
    }
}

/// `doctor.answer` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DoctorAnswerParams {
    /// Run id.
    pub run_id: String,
    /// Step id.
    pub step: String,
    /// One of the step's option values.
    pub answer: String,
    /// A note (≤ 1,000 chars).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

impl Check for DoctorAnswerParams {
    fn check(&self) -> Result<(), RpcError> {
        check_run_id(&self.run_id)?;
        if !is_id(&self.step, 64) || !is_id(&self.answer, 32) {
            return Err(RpcError::invalid("`step` and `answer` are ids"));
        }
        if self.note.as_ref().is_some_and(|n| n.chars().count() > MAX_NOTE_CHARS) {
            return Err(RpcError::invalid("`note` is at most 1,000 chars"));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------------------------
// Report
// ---------------------------------------------------------------------------------------------

/// `report.json` (§10.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorReport {
    /// [`REPORT_SCHEMA`].
    pub schema: String,
    /// The kit.
    pub kit: ReportKit,
    /// The tester.
    pub tester: ReportTester,
    /// Consent flags as answered.
    pub consent: BTreeMap<String, bool>,
    /// The device.
    pub device: ReportDevice,
    /// Runs (one per mode the tester ran it in).
    pub runs: Vec<ReportRun>,
    /// Results.
    pub results: Vec<ReportResult>,
    /// Answers to human steps.
    pub answers: Vec<ReportAnswer>,
    /// Measurements (raw samples in the archive's files).
    pub measurements: Vec<ReportMeasurement>,
}

/// `report.kit`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportKit {
    /// Kit version (MAJOR.MINOR.PATCH[-tag]).
    pub version: String,
    /// Source commit (lowercase hex), `null` for kit v0 run from a plain file.
    pub commit: Option<String>,
}

/// `report.tester`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportTester {
    /// Profile (kit) run.
    pub profile: String,
    /// The alias the tester chose (never their name).
    pub alias: String,
}

/// `report.device.dmi` (names only, never serials).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportDmi {
    /// `sys_vendor`.
    pub vendor: Option<String>,
    /// `product_name`.
    pub product: Option<String>,
    /// `board_name`.
    pub board: Option<String>,
}

/// `report.device.os` (os-release).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportOs {
    /// `ID`.
    pub id: Option<String>,
    /// `VERSION_ID`.
    pub version_id: Option<String>,
    /// `BUILD_ID`.
    pub build_id: Option<String>,
    /// `VARIANT_ID`.
    pub variant_id: Option<String>,
}

/// `report.device.steam`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReportSteam {
    /// The client build (CLSTAMP).
    pub client_build: Option<String>,
    /// Steam's bundler.
    pub bundler: Option<Bundler>,
}

/// `report.device.display`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportDisplay {
    /// Width in pixels.
    pub width: Option<u32>,
    /// Height in pixels.
    pub height: Option<u32>,
}

/// `report.device`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportDevice {
    /// DMI names.
    pub dmi: ReportDmi,
    /// os-release.
    pub os: ReportOs,
    /// `uname -r`.
    pub kernel: String,
    /// Package name → version (the packages the kit looks at).
    pub packages: BTreeMap<String, String>,
    /// Steam.
    pub steam: ReportSteam,
    /// Decky Loader present.
    pub decky: bool,
    /// The internal display.
    pub display: ReportDisplay,
}

/// The session mode a run was made in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    /// Game Mode (gamescope session).
    Gamemode,
    /// Desktop Mode.
    Desktop,
}

/// `report.runs[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportRun {
    /// Run id.
    pub id: String,
    /// Mode.
    pub mode: RunMode,
}

/// `report.results[]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportResult {
    /// Checklist item id.
    pub id: String,
    /// Run id.
    pub run: String,
    /// Status.
    pub status: CheckStatus,
    /// What was expected.
    pub expected: String,
    /// What was seen.
    pub observed: String,
    /// Probe data (JSON).
    pub data: Value,
    /// How long it took.
    pub ms: u64,
}

/// `report.answers[]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportAnswer {
    /// Step id.
    pub step: String,
    /// Option value.
    pub answer: String,
    /// Note (`""` when none).
    pub note: String,
    /// When (UTC, `YYYY-MM-DDTHH:MM:SSZ`).
    pub at: String,
}

/// `report.measurements[]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportMeasurement {
    /// Measurement id.
    pub id: String,
    /// The raw samples' file inside the archive (relative path).
    pub file: String,
    /// 50th percentile.
    pub p50: f64,
    /// 95th percentile.
    pub p95: f64,
    /// 99th percentile.
    pub p99: f64,
    /// Unit (`ms`, `W`, `MHz` …).
    pub unit: String,
}

/// Is `s` a UTC time `YYYY-MM-DDTHH:MM:SSZ`?
pub fn is_utc_time(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 20
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            19 => *c == b'Z',
            _ => c.is_ascii_digit(),
        })
}

impl DoctorReport {
    /// Decode a report and check the rules the types do not carry (schema id, versions, times,
    /// references between runs and results, and [`privacy_issues`]).
    pub fn parse(json: &str) -> Result<DoctorReport, Vec<String>> {
        let v: Value = serde_json::from_str(json).map_err(|e| vec![e.to_string()])?;
        let r: DoctorReport = serde_json::from_value(v.clone()).map_err(|e| vec![e.to_string()])?;
        let mut out = r.issues();
        out.extend(privacy_issues(&v, r.consent.get("includeGameNames").copied().unwrap_or(false)));
        if out.is_empty() {
            Ok(r)
        } else {
            Err(out)
        }
    }

    /// Rules of the report's own fields.
    pub fn issues(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.schema != REPORT_SCHEMA {
            out.push(format!("schema must be `{REPORT_SCHEMA}`"));
        }
        if !is_version(&self.kit.version) {
            out.push("kit.version must be MAJOR.MINOR.PATCH[-tag]".into());
        }
        if self
            .kit
            .commit
            .as_ref()
            .is_some_and(|c| !(7..=40).contains(&c.len()) || !c.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
        {
            out.push("kit.commit is 7–40 lowercase hex".into());
        }
        if !is_id(&self.tester.profile, 32) || !is_id(&self.tester.alias, 32) {
            out.push("tester.profile and tester.alias are 1–32 of [A-Za-z0-9._-]".into());
        }
        let runs: BTreeSet<&str> = self.runs.iter().map(|r| r.id.as_str()).collect();
        if runs.len() != self.runs.len() {
            out.push("run ids are unique".into());
        }
        for r in &self.results {
            if !runs.contains(r.run.as_str()) {
                out.push(format!("result `{}` names unknown run `{}`", r.id, r.run));
            }
        }
        for a in &self.answers {
            if !is_utc_time(&a.at) {
                out.push(format!("answer `{}`: `at` is YYYY-MM-DDTHH:MM:SSZ", a.step));
            }
            if a.note.chars().count() > MAX_NOTE_CHARS {
                out.push(format!("answer `{}`: note is at most 1,000 chars", a.step));
            }
        }
        for m in &self.measurements {
            if !crate::rules::is_package_path(&m.file) {
                out.push(format!("measurement `{}`: `file` is a relative path in the archive", m.id));
            }
            if !(m.p50 <= m.p95 && m.p95 <= m.p99) {
                out.push(format!("measurement `{}`: p50 ≤ p95 ≤ p99", m.id));
            }
        }
        out
    }
}

/// The archive name: `bathys-report-<kit version>-<profile>-<UTC time>-<6 hex>.tar.gz` with the
/// time written `YYYYMMDDTHHMMSSZ`.
pub fn report_file_name(kit_version: &str, profile: &str, utc_basic: &str, hex6: &str) -> String {
    format!("bathys-report-{kit_version}-{profile}-{utc_basic}-{hex6}.tar.gz")
}

/// Keys whose values are versions: a dotted four-part number there is a version, not an IPv4
/// address (§10.1), unless it lies in a [`PRIVATE_IPV4_RANGES`] range.
pub const VERSION_KEYS: &[&str] = &["version", "versionId", "buildId", "clientBuild", "kernel"];

/// The object whose member values are package versions (`device.packages`, §10.1).
pub const PACKAGES_PATH: &str = "$.device.packages";

/// IPv4 ranges (address, prefix length) that are reported wherever they appear, version keys
/// included: 10/8, 100.64/10, 169.254/16, 172.16/12 and 192.168/16.
pub const PRIVATE_IPV4_RANGES: &[([u8; 4], u8)] =
    &[([10, 0, 0, 0], 8), ([100, 64, 0, 0], 10), ([169, 254, 0, 0], 16), ([172, 16, 0, 0], 12), ([192, 168, 0, 0], 16)];

/// Is `ip` in one of [`PRIVATE_IPV4_RANGES`]?
pub fn is_private_ipv4(ip: [u8; 4]) -> bool {
    let n = u32::from_be_bytes(ip);
    PRIVATE_IPV4_RANGES.iter().any(|(net, len)| {
        let mask = if *len == 0 { 0 } else { u32::MAX << (32 - u32::from(*len)) };
        n & mask == u32::from_be_bytes(*net) & mask
    })
}

/// Is a dotted four-part number `ip` found under `key` (in the object at `parent`) a version
/// rather than an address (§10.1)? It is when the key is one of [`VERSION_KEYS`] or the value is
/// a member of [`PACKAGES_PATH`], and the number is not in a [`PRIVATE_IPV4_RANGES`] range.
pub fn dotted_quad_is_version(parent: &str, key: &str, ip: [u8; 4]) -> bool {
    (VERSION_KEYS.contains(&key) || parent == PACKAGES_PATH) && !is_private_ipv4(ip)
}

/// Every string in a report (keys included) that looks like something the archive must never
/// contain (§10.1): a SteamID64, a MAC address, a UUID, an IP address other than 127.0.0.1 and
/// 0.0.0.0, a home path that names the user (`/home/<user>/`, paths become `~`), or (unless
/// `include_game_names`) an `appid` key. A dotted four-part number in the value of a version key
/// ([`dotted_quad_is_version`]: gamescope `3.16.30.2`, a package `1.0.0.85-1`) is a version, not
/// an address. Names (persona, account, user, host) cannot be found by pattern; the probes never
/// read them.
pub fn privacy_issues(v: &Value, include_game_names: bool) -> Vec<String> {
    let mut out = Vec::new();
    /// `version`: the (parent path, key) of a value whose dotted quads may be versions.
    fn scan(s: &str, at: &str, version: Option<(&str, &str)>, out: &mut Vec<String>) {
        let b = s.as_bytes();
        // SteamID64: 17 digits starting 7656119.
        for i in 0..b.len() {
            let digit_run = |start: usize| b[start..].iter().take_while(|c| c.is_ascii_digit()).count();
            if (i == 0 || !b[i - 1].is_ascii_digit()) && b[i..].starts_with(b"7656119") && digit_run(i) == 17 {
                out.push(format!("{at}: looks like a SteamID64"));
            }
        }
        let hexish = |w: &[u8]| w.iter().all(|c| c.is_ascii_hexdigit());
        for w in b.windows(17) {
            if (0..17).all(|i| if i % 3 == 2 { w[i] == b':' || w[i] == b'-' } else { w[i].is_ascii_hexdigit() }) && w[2] == w[5] {
                out.push(format!("{at}: looks like a MAC address"));
                break;
            }
        }
        for w in b.windows(36) {
            if [8, 13, 18, 23].iter().all(|&i| w[i] == b'-')
                && hexish(&w[..8])
                && hexish(&w[9..13])
                && hexish(&w[14..18])
                && hexish(&w[19..23])
                && hexish(&w[24..])
            {
                out.push(format!("{at}: looks like a UUID"));
                break;
            }
        }
        for tok in s.split(|c: char| !(c.is_ascii_digit() || c == '.')) {
            let parts: Vec<&str> = tok.trim_matches('.').split('.').collect();
            if parts.len() == 4 && parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u16>().is_ok_and(|n| n <= 255)) {
                let octets: Vec<u8> = parts.iter().filter_map(|p| p.parse().ok()).collect();
                let quad = [octets[0], octets[1], octets[2], octets[3]];
                if version.is_some_and(|(parent, key)| dotted_quad_is_version(parent, key, quad)) {
                    continue;
                }
                let ip = parts.join(".");
                if ip != "127.0.0.1" && ip != "0.0.0.0" {
                    out.push(format!("{at}: contains IP address {ip}"));
                }
            }
        }
        if let Some(i) = s.find("/home/") {
            let rest = &s[i + 6..];
            if rest.split('/').next().is_some_and(|u| !u.is_empty()) {
                out.push(format!("{at}: names a home directory (write `~`)"));
            }
        }
    }
    fn walk(v: &Value, at: &str, version: Option<(&str, &str)>, games: bool, out: &mut Vec<String>) {
        match v {
            Value::String(s) => scan(s, at, version, out),
            Value::Number(n) => scan(&n.to_string(), at, None, out),
            Value::Array(a) => a.iter().enumerate().for_each(|(i, x)| walk(x, &format!("{at}[{i}]"), None, games, out)),
            Value::Object(m) => {
                for (k, x) in m {
                    let here = format!("{at}.{k}");
                    scan(k, &here, None, out);
                    if !games && (k.eq_ignore_ascii_case("appid") || k.eq_ignore_ascii_case("gameName")) {
                        out.push(format!("{here}: game names and appids need includeGameNames"));
                    }
                    walk(x, &here, Some((at, k.as_str())), games, out);
                }
            }
            _ => {}
        }
    }
    walk(v, "$", None, include_game_names, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spec() -> &'static str {
        include_str!("../../../docs/spec/SPEC.md")
    }

    pub(crate) fn sample_checklist() -> Value {
        json!({
            "schema": CHECKLIST_SCHEMA,
            "kitVersion": "0.1.0-tester",
            "consentFlags": [
                {"id": "includeGameNames", "title": "Include game names", "default": false},
                {"id": "screenshots", "title": "Include screenshots I approve", "default": false},
                {"id": "hardwareWrites", "title": "Change TDP for a few seconds", "default": false, "undo": "restored within 5 s"},
                {"id": "steamRestart", "title": "Restart Steam up to 3 times", "default": false},
                {"id": "l2", "title": "Connect to Steam's debugger", "default": false},
                {"id": "l3", "title": "Add a Quick Access tab", "default": false}
            ],
            "profiles": {"v0": {"title": "Kit v0", "minutes": 10}, "v1": {"title": "Kit v1"}, "v2": {"title": "Kit v2"}},
            "items": [
                {"id": "K1", "question": "Install works without a password", "kind": "auto", "profiles": ["v1"], "consent": []},
                {"id": "HS1", "question": "Home opens while a game runs", "kind": "guided", "profiles": ["v1", "v2"], "consent": [],
                 "steps": [{"id": "HS1.a", "say": "Press the Home shortcut.", "options": [{"value": "yes", "label": "It opened"}, {"value": "no", "label": "It did not"}]}]},
                {"id": "X1", "question": "RootManager probe", "kind": "excluded", "profiles": [], "consent": []}
            ]
        })
    }

    pub(crate) fn sample_report() -> Value {
        json!({
            "schema": REPORT_SCHEMA,
            "kit": {"version": "0.1.0", "commit": "0123abc"},
            "tester": {"profile": "v1", "alias": "tester-a"},
            "consent": {"includeGameNames": false, "screenshots": false, "hardwareWrites": true, "steamRestart": false, "l2": false, "l3": false},
            "device": {"dmi": {"vendor": "Valve", "product": "Jupiter", "board": "Jupiter"},
                       "os": {"id": "steamos", "versionId": "3.7.13", "buildId": "20250630.1", "variantId": null},
                       "kernel": "6.11.11-valve12-1-neptune-611", "packages": {"gamescope": "3.16.4"},
                       "steam": {"clientBuild": "1750000000", "bundler": "vite"}, "decky": false,
                       "display": {"width": 1280, "height": 800}},
            "runs": [{"id": "r1", "mode": "gamemode"}],
            "results": [{"id": "K1", "run": "r1", "status": "pass", "expected": "exit 0", "observed": "exit 0", "data": {"listen": "127.0.0.1:8080"}, "ms": 812}],
            "answers": [{"step": "HS1.a", "answer": "yes", "note": "", "at": "2026-11-28T10:00:00Z"}],
            "measurements": [{"id": "M1", "file": "measurements/home-open.csv", "p50": 120.0, "p95": 180.5, "p99": 210.0, "unit": "ms"}]
        })
    }

    #[test]
    fn spec_values() {
        let s = spec();
        let s101 = &s[s.find("### 10.1").unwrap()..s.find("## 11.").unwrap()];
        for st in CheckStatus::ALL {
            assert!(s101.contains(&format!("`{}`", st.as_str())), "{st:?}");
        }
        assert!(s101.contains(REPORT_SCHEMA) && s.contains(CHECKLIST_SCHEMA));
        assert!(s101.contains("≤ 25 MiB"));
        for k in KITS {
            assert!(s101.contains(&format!("Kit {k}")), "{k}");
        }
        for key in ["schema", "kit", "tester", "consent", "device", "runs", "results", "answers", "measurements"] {
            assert!(s101.contains(&format!("{key}:")) || s101.contains(&format!("{{{key},")), "{key}");
        }
        let run = &s[s.find("- `doctor.run`: `consent`").unwrap()..s.find("- `remote.pair.start`").unwrap()];
        for f in REQUIRED_CONSENT_FLAGS {
            assert!(run.contains(&format!("`{f}`")), "{f}");
        }
        assert!(run.contains("(1–8 entries)") && run.contains("≤ 1,000 chars"));
        for st in ["running", "waiting", "done", "error"] {
            assert!(run.contains(&format!("\"{st}\"")), "{st}");
        }
    }

    #[test]
    fn checklist_rules() {
        let c = Checklist::parse(&sample_checklist().to_string()).unwrap();
        assert_eq!(c.profile("v1").count(), 2);
        assert_eq!(c.step("HS1.a").unwrap().options.len(), 2);
        let mut bad = sample_checklist();
        bad["consentFlags"].as_array_mut().unwrap().remove(0);
        bad["items"][0]["profiles"] = json!(["v9"]);
        bad["items"][0]["steps"] = bad["items"][1]["steps"].clone();
        bad["items"][1]["steps"][0]["options"] = json!([]);
        bad["items"][2]["consent"] = json!(["nope"]);
        let Err(ChecklistError::Rules(i)) = Checklist::parse(&bad.to_string()) else { panic!() };
        assert_eq!(i.len(), 6, "{i:?}");
        let mut extra = sample_checklist();
        extra["items"][0]["extra"] = json!(1);
        assert!(matches!(Checklist::parse(&extra.to_string()), Err(ChecklistError::Decode(_))));
    }

    #[test]
    fn run_and_answer() {
        let c = Checklist::parse(&sample_checklist().to_string()).unwrap();
        let p: DoctorRunParams = serde_json::from_value(json!({"consent": {"l2": true}})).unwrap();
        assert!(p.check().is_ok() && c.check_run(&p).is_ok());
        let resolved = c.resolve_consent(&p.consent).unwrap();
        assert_eq!(resolved.len(), 6);
        assert!(resolved["l2"] && !resolved["l3"]);
        let p: DoctorRunParams = serde_json::from_value(json!({"consent": {"telemetry": true}})).unwrap();
        assert!(c.check_run(&p).is_err());
        let p: DoctorRunParams = serde_json::from_value(json!({"ids": ["K1", "Z9"], "consent": {}})).unwrap();
        assert!(c.check_run(&p).is_err());
        let p: DoctorRunParams = serde_json::from_value(json!({"ids": ["K1", "K1"], "consent": {}})).unwrap();
        assert!(p.check().is_err());
        let step = c.step("HS1.a").unwrap();
        let a: DoctorAnswerParams = serde_json::from_value(json!({"runId": "r1", "step": "HS1.a", "answer": "yes"})).unwrap();
        assert!(a.check().is_ok() && c.check_answer(step, &a).is_ok());
        let a: DoctorAnswerParams = serde_json::from_value(json!({"runId": "r1", "step": "HS1.a", "answer": "maybe"})).unwrap();
        assert!(c.check_answer(step, &a).is_err());
        let a: DoctorAnswerParams =
            serde_json::from_value(json!({"runId": "r1", "step": "HS1.a", "answer": "yes", "note": "é".repeat(1001)})).unwrap();
        assert!(a.check().is_err());
        assert!(serde_json::from_value::<DoctorStatus>(json!({"state": "running", "results": [{"id": "K1", "status": "pass"}]})).is_ok());
        assert!(serde_json::from_value::<DoctorStatus>(json!({"state": "waiting", "results": []})).is_err());
        assert!(serde_json::from_value::<DoctorStatus>(json!({"state": "waiting", "results": [], "step": step})).is_ok());
        assert!(serde_json::from_value::<DoctorStatus>(json!({"state": "done", "results": [], "step": step})).is_err());
        let nine =
            json!({"id": "s", "say": "x", "options": (0..9).map(|i| json!({"value": format!("o{i}"), "label": "L"})).collect::<Vec<_>>()});
        assert!(serde_json::from_value::<DoctorStatus>(json!({"state": "waiting", "results": [], "step": nine})).is_err());
    }

    #[test]
    fn report_rules() {
        let r = DoctorReport::parse(&sample_report().to_string()).unwrap();
        assert_eq!(r.results[0].status, CheckStatus::Pass);
        let mut bad = sample_report();
        bad["results"][0]["run"] = json!("r2");
        bad["answers"][0]["at"] = json!("2026-11-28 10:00");
        bad["measurements"][0]["file"] = json!("/tmp/x.csv");
        bad["results"][0]["data"] = json!({"owner": "76561198000000000", "mac": "aa:bb:cc:dd:ee:ff", "ip": "192.168.1.20",
                                           "boot": "0f8e2c1a-7d3b-4c5e-9f00-112233445566", "path": "/home/deck/x", "appid": 570});
        let Err(i) = DoctorReport::parse(&bad.to_string()) else { panic!() };
        assert_eq!(i.len(), 9, "{i:?}");
        let mut ok = sample_report();
        ok["consent"]["includeGameNames"] = json!(true);
        ok["results"][0]["data"] = json!({"appid": 570, "listen": "0.0.0.0:8080", "home": "~/.local/share/x", "build": "20250630.1"});
        assert!(DoctorReport::parse(&ok.to_string()).is_ok());
        assert!(is_utc_time("2026-11-28T10:00:00Z") && !is_utc_time("2026-11-28T10:00:00"));
        // Dotted four-part versions under version keys and package versions are not addresses;
        // private ranges are reported even there; elsewhere every dotted quad is reported.
        let report = json!({"device": {"kernel": "6.11.0.1-valve", "os": {"versionId": "3.7.13.1", "buildId": "20250630.1.2.3"},
                                       "packages": {"gamescope": "3.16.30.2", "libfoo": "1.0.0.85-1", "evil": "192.168.1.20"},
                                       "steam": {"clientBuild": "1.0.0.81"}},
                            "results": [{"data": {"version": "10.1.2.3", "observed": "3.16.30.2", "gamescopeVersion": "3.16.30.2",
                                                   "nested": {"version": "172.20.0.1"}, "list": {"version": ["3.16.30.2"]}}}]});
        let issues = privacy_issues(&report, false);
        let flagged: Vec<&str> = issues.iter().map(|i| i.split(": ").next().unwrap()).collect();
        assert_eq!(
            flagged,
            [
                "$.device.packages.evil",
                "$.results[0].data.gamescopeVersion",
                "$.results[0].data.list.version[0]",
                "$.results[0].data.nested.version",
                "$.results[0].data.observed",
                "$.results[0].data.version",
            ],
            "{issues:?}"
        );
        for (ip, private) in [
            ([10, 9, 9, 9], true),
            ([100, 64, 0, 1], true),
            ([100, 128, 0, 1], false),
            ([169, 254, 3, 4], true),
            ([172, 15, 0, 1], false),
            ([172, 16, 0, 1], true),
            ([172, 31, 255, 255], true),
            ([172, 32, 0, 1], false),
            ([192, 168, 0, 1], true),
            ([3, 16, 30, 2], false),
        ] {
            assert_eq!(is_private_ipv4(ip), private, "{ip:?}");
        }
        assert!(dotted_quad_is_version("$.device", "kernel", [6, 11, 0, 1]));
        assert!(!dotted_quad_is_version("$.device", "kernel", [10, 11, 0, 1]));
        assert!(!dotted_quad_is_version("$.device", "Version", [3, 16, 30, 2]), "exact key names");
        assert_eq!(report_file_name("0.1.0", "v1", "20261128T100000Z", "a1b2c3"), "bathys-report-0.1.0-v1-20261128T100000Z-a1b2c3.tar.gz");
    }
}
