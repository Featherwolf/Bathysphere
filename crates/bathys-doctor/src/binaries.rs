// SPDX-License-Identifier: GPL-2.0-or-later
//! Kit v1 probes that need Bathysphere's own binaries or a running session (SPEC §10.1):
//! the sandbox escape selftest under a per-run token, runtime cold start and memory, the plugin
//! scope's `MemoryMax` (an alloc selftest past it), image decode time in the media worker under
//! its scope, CDP reachability (only while L2 is on), gamescope's atoms and action binding, the
//! Home shortcut, the install and hostd's unit.
//!
//! None of them changes a setting or writes outside a fresh `mkdtemp("/tmp/bathys-XXXXXXXX")`
//! directory and the module cache hostd uses (`cache/modules/`). Hardware writes are not here:
//! only hostd calls hardware backends (SPEC §1), so kit v1's read-set-restore check runs in
//! hostd's `doctor.run`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use bathys_proto::doctor::CheckStatus;
use bathys_sandbox::{
    probe as sbprobe, CgroupLimits, Isolation, SandboxExit, SandboxSpec, ScopeRunner, Selftest, SelftestParams,
    SelftestResult, SpawnOptions,
};
use serde_json::{json, Value};

use crate::env::Env;
use crate::facts::Facts;
use crate::fsx;

/// One probe's verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    /// Status.
    pub status: CheckStatus,
    /// What was seen, in a line.
    pub observed: String,
    /// Typed data.
    pub data: Value,
    /// How long it took.
    pub ms: u64,
}

impl Probe {
    fn new(status: CheckStatus, observed: impl Into<String>, data: Value, t: Instant) -> Probe {
        Probe { status, observed: observed.into(), data, ms: t.elapsed().as_millis() as u64 }
    }
}

/// Raw samples written to `measurements/<file>` in the archive.
#[derive(Debug, Clone, PartialEq)]
pub struct Measurement {
    /// Measurement id.
    pub id: String,
    /// File name below `measurements/`.
    pub file: String,
    /// Samples.
    pub samples: Vec<f64>,
    /// Unit.
    pub unit: String,
}

impl Measurement {
    /// Nearest-rank percentile.
    pub fn pct(&self, p: f64) -> f64 {
        if self.samples.is_empty() {
            return 0.0;
        }
        let mut s = self.samples.clone();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let rank = ((p / 100.0) * s.len() as f64).ceil().max(1.0) as usize;
        s[rank.min(s.len()) - 1]
    }

    /// The CSV body: `sample,<unit>`.
    pub fn csv(&self) -> String {
        let mut out = format!("sample,{}\n", self.unit);
        for (i, v) in self.samples.iter().enumerate() {
            out.push_str(&format!("{},{v}\n", i + 1));
        }
        out
    }
}

/// Where the binaries are and what the probes may touch.
#[derive(Debug, Clone)]
pub struct BinaryConfig {
    /// `bathys-sandbox`.
    pub sandbox_exec: PathBuf,
    /// `runtime.wasm`.
    pub runtime_wasm: PathBuf,
    /// The module cache (`cache/modules/`), shared with hostd.
    pub module_cache: PathBuf,
    /// Installed prefix (`bin/`, `share/`).
    pub prefix: PathBuf,
    /// hostd's state dir (install manifest).
    pub state_dir: PathBuf,
    /// Cold-start samples.
    pub cold_start_samples: usize,
    /// Run the probes that start a sandbox.
    pub sandbox: bool,
    /// Use a cgroup scope for sandboxes (as hostd does).
    pub cgroup_scope: bool,
    /// The DevTools endpoint (normally 127.0.0.1:8080).
    pub cdp: (String, u16),
    /// `layers.l2` (`None`: unknown).
    pub l2_on: Option<bool>,
    /// An X display to probe instead of the session's (tests).
    pub x_display: Option<String>,
    /// hostd answered on its socket (`None`: not asked).
    pub hostd_reachable: Option<bool>,
}

fn mkdtemp() -> std::io::Result<tempfile::TempDir> {
    // SPEC §1: /tmp paths only from mkdtemp("/tmp/bathys-XXXXXXXX") (0700, owned by the user).
    tempfile::Builder::new().prefix("bathys-").rand_bytes(8).tempdir_in("/tmp")
}

fn choose_isolation(exec: &Path) -> Result<Isolation, String> {
    let host = sbprobe::probe();
    let bwrap = sbprobe::find_in_path("bwrap").ok_or_else(|| "bubblewrap not found".to_string());
    let check = match &bwrap {
        Ok(b) => sbprobe::check_bwrap(b, exec),
        Err(e) => Err(e.clone()),
    };
    host.choose(&check)
}

fn spawn_opts(cfg: &BinaryConfig) -> SpawnOptions {
    SpawnOptions { scope: scope_runner(cfg), ..SpawnOptions::default() }
}

/// The scope runner hostd would use: `systemd-run --user --scope`, or none when cgroup scopes are
/// off.
fn scope_runner(cfg: &BinaryConfig) -> Arc<dyn ScopeRunner> {
    if cfg.cgroup_scope {
        SpawnOptions::default().scope
    } else {
        Arc::new(bathys_sandbox::NoScope)
    }
}

/// A scope with fixed limits, whatever the sandbox's linear-memory cap: the plugin scope's
/// limits around a selftest allowed to grow past them, so only the scope can stop it.
#[derive(Debug)]
struct FixedLimits {
    inner: Arc<dyn ScopeRunner>,
    limits: CgroupLimits,
}

impl ScopeRunner for FixedLimits {
    fn prefix(&self, unit: &str, _limits: &CgroupLimits) -> Result<Vec<std::ffi::OsString>, String> {
        self.inner.prefix(unit, &self.limits)
    }
    fn env(&self) -> Vec<(std::ffi::OsString, std::ffi::OsString)> {
        self.inner.env()
    }
    fn refused(&self, why: &str) {
        self.inner.refused(why);
    }
}

/// The runtime's exit code at its heap limit (bathys-runtime `EXIT_OOM`).
pub const EXIT_RUNTIME_OOM: i32 = 5;

/// HS8: does the plugin scope's `MemoryMax` stop a sandbox? `bathys-sandbox --selftest
/// alloc=<MemoryMax + 16 MiB>` under a per-run token, in a scope with a plugin sandbox's limits
/// (`MemoryMax=128M`, no swap, `CPUQuota=50%`) but with its linear-memory cap raised above them,
/// so only the scope can stop it. Pass: killed (`SIGKILL`, the cgroup's OOM killer) or exit 5;
/// the isolation report's `cgroup` says whether it ran in a scope at all.
pub fn memory_max(cfg: &BinaryConfig) -> Probe {
    memory_max_with(cfg, scope_runner(cfg))
}

/// [`memory_max`] with another scope runner (tests, or hostd's own).
pub fn memory_max_with(cfg: &BinaryConfig, scope: Arc<dyn ScopeRunner>) -> Probe {
    let t = Instant::now();
    if let Some(m) = binaries_missing(cfg) {
        return Probe::new(CheckStatus::Error, m, json!({}), t);
    }
    let iso = match choose_isolation(&cfg.sandbox_exec) {
        Ok(i) => i,
        Err(e) => {
            return Probe::new(CheckStatus::Fail, format!("no sandbox can start here: {e}"), json!({"reason": e}), t)
        }
    };
    let Ok(dir) = mkdtemp() else {
        return Probe::new(CheckStatus::Error, "could not create a temporary directory", json!({}), t);
    };
    let limits = CgroupLimits::for_memory_limit(bathys_sandbox::DEFAULT_MEMORY_LIMIT_MB);
    let target = limits.memory_max_mb + 16;
    let spec = SandboxSpec {
        isolation: iso,
        memory_limit_mb: target + 16,
        ..SandboxSpec::new(dir.path(), &cfg.runtime_wasm, &cfg.sandbox_exec)
    };
    let opts = SpawnOptions { scope: Arc::new(FixedLimits { inner: scope, limits }), ..SpawnOptions::default() };
    let mut data = json!({"mode": format!("{iso:?}"), "memoryMaxMiB": limits.memory_max_mb, "memorySwapMaxMiB": limits.memory_swap_max_mb,
                          "cpuQuotaPercent": limits.cpu_quota_percent, "requestedMiB": target, "tokenChecked": true});
    let out = match bathys_sandbox::run_selftest(
        &spec,
        Selftest::Alloc { mb: target },
        &SelftestParams::default(),
        &opts,
        Duration::from_secs(60),
    ) {
        Ok(o) => o,
        Err(e) => return Probe::new(CheckStatus::Error, format!("selftest failed: {e}"), data, t),
    };
    data["isolation"] = serde_json::to_value(&out.report).unwrap_or(Value::Null);
    data["cgroup"] = json!(out.report.cgroup);
    data["exit"] = json!(format!("{:?}", out.exit));
    let granted = match &out.result {
        Some(SelftestResult::Alloc(a)) => Some(a.granted_mb),
        _ => None,
    };
    data["grantedMiB"] = json!(granted);
    let max = limits.memory_max_mb;
    if !out.report.cgroup {
        let why = out.report.reason.clone().unwrap_or_else(|| "no scope".into());
        return Probe::new(
            CheckStatus::Fail,
            format!("the sandbox ran without a cgroup scope ({why}), so nothing limits its memory"),
            data,
            t,
        );
    }
    match (out.exit, granted) {
        (SandboxExit::Signal(9), _) => Probe::new(
            CheckStatus::Pass,
            format!("killed (SIGKILL) by its scope's MemoryMax={max}M before it held {target} MiB"),
            data,
            t,
        ),
        (SandboxExit::Runtime(EXIT_RUNTIME_OOM), _) => Probe::new(
            CheckStatus::Pass,
            format!("stopped at its memory limit (exit {EXIT_RUNTIME_OOM}) under MemoryMax={max}M"),
            data,
            t,
        ),
        (SandboxExit::Clean, Some(g)) if g >= target => Probe::new(
            CheckStatus::Fail,
            format!("grew to {g} MiB in a scope with MemoryMax={max}M: the scope did not stop it"),
            data,
            t,
        ),
        (SandboxExit::Clean, Some(g)) => Probe::new(
            CheckStatus::Error,
            format!("the linear-memory cap stopped it at {g} MiB before MemoryMax={max}M was reached"),
            data,
            t,
        ),
        (exit, _) => {
            data["stderr"] = json!(out.stderr.lines().take(5).collect::<Vec<_>>());
            Probe::new(CheckStatus::Error, format!("the alloc selftest ended with {exit:?}"), data, t)
        }
    }
}

/// The images [`media_timing`] decodes: `(id, width, height)`.
pub const MEDIA_IMAGES: &[(&str, u32, u32)] = &[("jpeg1080p", 1920, 1080), ("jpeg4k", 3840, 2160)];

/// Samples per image in [`media_timing`] (after one untimed request that starts the worker).
pub const MEDIA_SAMPLES: usize = 3;

/// The decode budget per image (§5.1).
pub const MEDIA_BUDGET_MS: f64 = 2000.0;

/// A photo-like test image (gradients, waves and noise, the same as bathys-media's own
/// measurements) as a baseline 4:2:0 JPEG of quality 85. Made at run time and the same on every
/// device, so the doctor carries no image files and the times compare.
pub fn test_jpeg(w: u32, h: u32) -> Vec<u8> {
    let mut data = Vec::with_capacity((w * h * 3) as usize);
    let mut s = 0x9e37_79b9u32;
    for y in 0..h {
        for x in 0..w {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let n = (s & 15) as i32 - 8;
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            let wave = ((fx * 37.0).sin() * (fy * 23.0).cos() * 40.0) as i32;
            let r = (fx * 200.0) as i32 + wave + n;
            let g = (fy * 180.0) as i32 + 30 - wave / 2 + n;
            let b = ((fx + fy) * 90.0) as i32 + 40 + n;
            data.extend_from_slice(&[r.clamp(0, 255) as u8, g.clamp(0, 255) as u8, b.clamp(0, 255) as u8]);
        }
    }
    let mut out = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut out, 85);
    enc.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_2_0);
    if enc.encode(&data, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).is_err() {
        return Vec::new();
    }
    out
}

/// HS9: how long the media worker takes for a 1080p and a 4K JPEG under its scope
/// (`MemoryMax=256M`, `CPUQuota=50%`), as hostd runs it: the measurement the 2 s decode budget is
/// set from (D-MEDIA-BUDGET). Each image goes [`MEDIA_SAMPLES`] times through a
/// [`bathys_media::client::MediaWorker`] with media.wasm from the install.
pub fn media_timing(cfg: &BinaryConfig) -> (Probe, Vec<Measurement>) {
    media_timing_with(cfg, &cfg.prefix.join("share/bathysphere/media.wasm"), scope_runner(cfg))
}

/// [`media_timing`] with another media.wasm and scope runner (tests).
pub fn media_timing_with(
    cfg: &BinaryConfig,
    media_wasm: &Path,
    scope: Arc<dyn ScopeRunner>,
) -> (Probe, Vec<Measurement>) {
    use bathys_media::client::{MediaConfig, MediaError, MediaWorker};
    use bathys_media::frame::Request;
    let t = Instant::now();
    if !cfg.sandbox_exec.is_file() || !media_wasm.is_file() {
        let what = if cfg.sandbox_exec.is_file() { media_wasm } else { &cfg.sandbox_exec };
        return (Probe::new(CheckStatus::Error, format!("{} not found", what.display()), json!({}), t), vec![]);
    }
    let iso = match choose_isolation(&cfg.sandbox_exec) {
        Ok(i) => i,
        Err(e) => {
            return (
                Probe::new(CheckStatus::Fail, format!("no sandbox can start here: {e}"), json!({"reason": e}), t),
                vec![],
            )
        }
    };
    let Ok(dir) = mkdtemp() else {
        return (Probe::new(CheckStatus::Error, "could not create a temporary directory", json!({}), t), vec![]);
    };
    let empty = dir.path().join("empty");
    if std::fs::create_dir(&empty).is_err() {
        return (Probe::new(CheckStatus::Error, "could not create a temporary directory", json!({}), t), vec![]);
    }
    let mut mc = MediaConfig::new(&cfg.sandbox_exec, media_wasm, &empty, iso);
    mc.spawn = SpawnOptions { scope, ..SpawnOptions::default() };
    if std::fs::create_dir_all(&cfg.module_cache).is_ok() {
        mc.cache_dir = Some(cfg.module_cache.clone());
    }
    let worker = match MediaWorker::new(mc) {
        Ok(w) => w,
        Err(e) => {
            return (Probe::new(CheckStatus::Error, format!("media worker: {e}"), json!({}), t), vec![]);
        }
    };
    let limits = CgroupLimits::for_memory_limit(bathys_sandbox::MEDIA_MEMORY_LIMIT_MB);
    let status_of = |r: &Result<bathys_media::client::Encoded, MediaError>| match r {
        Ok(_) => "ok".to_owned(),
        Err(MediaError::Refused) => "refused".into(),
        Err(MediaError::Failed(_)) => "failed".into(),
        Err(MediaError::Timeout(_)) => "timeout".into(),
        Err(MediaError::Crashed(_)) => "crashed".into(),
        Err(e) => format!("error: {e}"),
    };
    let mut images = Vec::new();
    let mut measurements = Vec::new();
    let mut summary: Vec<String> = Vec::new();
    let mut all_ok = true;
    let mut started = None;
    for (n, (id, w, h)) in MEDIA_IMAGES.iter().enumerate() {
        let jpeg = test_jpeg(*w, *h);
        if n == 0 {
            // Starts the worker (and precompiles media.wasm): not timed.
            let r = worker.request(&jpeg, Request::Auto);
            if let Err(e @ (MediaError::Spawn(_) | MediaError::Unavailable(_))) = &r {
                return (
                    Probe::new(CheckStatus::Error, format!("the media worker did not start: {e}"), json!({}), t),
                    vec![],
                );
            }
            started = Some(status_of(&r));
        }
        // Times of the requests that came back (the measurement), and of every request with its
        // status and, for one that did not come back, why: a decode that runs out of its budget
        // is what this probe is for.
        let mut ms = Vec::new();
        let mut every_ms = Vec::new();
        let mut statuses = Vec::new();
        let mut errors: Vec<String> = Vec::new();
        let mut out = Value::Null;
        for _ in 0..MEDIA_SAMPLES {
            let t0 = Instant::now();
            let r = worker.request(&jpeg, Request::Auto);
            let took = t0.elapsed().as_secs_f64() * 1000.0;
            let st = status_of(&r);
            every_ms.push((took * 10.0).round() / 10.0);
            match &r {
                Ok(e) => {
                    out = json!({"format": format!("{:?}", e.format), "width": e.width, "height": e.height, "bytes": e.bytes.len()});
                    ms.push(took);
                }
                Err(e) => {
                    all_ok = false;
                    let why: String = e.to_string().chars().take(160).collect();
                    if !errors.contains(&why) {
                        errors.push(why);
                    }
                }
            }
            statuses.push(st);
        }
        let m = Measurement {
            id: format!("HS9.{id}"),
            file: format!("media-{id}.csv"),
            samples: ms.clone(),
            unit: "ms".into(),
        };
        let back = ms.len();
        let pct = |q: f64| if back == 0 { Value::Null } else { json!(m.pct(q)) };
        images.push(json!({"id": id, "width": w, "height": h, "inputBytes": jpeg.len(), "status": statuses,
                           "ms": every_ms, "errors": errors, "p50Ms": pct(50.0), "p95Ms": pct(95.0), "output": out}));
        if back == MEDIA_SAMPLES {
            summary.push(format!("{id} p95 {:.0} ms", m.pct(95.0)));
        } else {
            let slowest = every_ms.iter().copied().fold(0.0_f64, f64::max);
            let first = statuses.iter().find(|s| *s != "ok").cloned().unwrap_or_default();
            summary.push(format!(
                "{id} {} of {MEDIA_SAMPLES} not back ({first}, slowest request {slowest:.0} ms)",
                MEDIA_SAMPLES - back
            ));
        }
        if back > 0 {
            measurements.push(m);
        }
    }
    let st = worker.status();
    let isolation = st.isolation.as_ref().map(|r| serde_json::to_value(r).unwrap_or(Value::Null));
    let cgroup = st.isolation.as_ref().map(|r| r.cgroup);
    let over = measurements.iter().any(|m| m.pct(95.0) > MEDIA_BUDGET_MS);
    let data = json!({"images": images, "warmUp": started, "isolation": isolation, "cgroup": cgroup, "mode": format!("{iso:?}"),
                      "precompiled": st.precompiled, "memoryMaxMiB": limits.memory_max_mb, "cpuQuotaPercent": limits.cpu_quota_percent,
                      "budgetMs": MEDIA_BUDGET_MS, "timeouts": st.timeouts, "failed": st.failed});
    drop(worker);
    let scope = if cgroup == Some(true) { "in its scope" } else { "without a cgroup scope" };
    let status = if all_ok && !over && cgroup == Some(true) { CheckStatus::Pass } else { CheckStatus::Warn };
    let observed = if all_ok {
        format!("{} ({scope})", summary.join(", "))
    } else {
        format!("not every image came back ({scope}): {}", summary.join(", "))
    };
    (Probe::new(status, observed, data, t), measurements)
}

fn binaries_missing(cfg: &BinaryConfig) -> Option<String> {
    for (p, what) in [(&cfg.sandbox_exec, "bathys-sandbox"), (&cfg.runtime_wasm, "runtime.wasm")] {
        if !p.is_file() {
            return Some(format!("{what} not found ({})", p.display()));
        }
    }
    None
}

/// HS5: `bathys-sandbox --selftest escape` in a sandbox launched like a plugin's, with a
/// per-run token on a pipe.
pub fn sandbox_selftest(cfg: &BinaryConfig) -> Probe {
    let t = Instant::now();
    if let Some(m) = binaries_missing(cfg) {
        return Probe::new(CheckStatus::Error, m, json!({}), t);
    }
    let iso = match choose_isolation(&cfg.sandbox_exec) {
        Ok(i) => i,
        Err(e) => {
            return Probe::new(CheckStatus::Fail, format!("no sandbox can start here: {e}"), json!({"reason": e}), t)
        }
    };
    let Ok(dir) = mkdtemp() else {
        return Probe::new(CheckStatus::Error, "could not create a temporary directory", json!({}), t);
    };
    let spec = SandboxSpec { isolation: iso, ..SandboxSpec::new(dir.path(), &cfg.runtime_wasm, &cfg.sandbox_exec) };
    let params = SelftestParams::default();
    match bathys_sandbox::run_selftest(&spec, Selftest::Escape, &params, &spawn_opts(cfg), Duration::from_secs(60)) {
        Ok(out) => {
            let iso_v = serde_json::to_value(&out.report).unwrap_or(Value::Null);
            match out.result {
                Some(SelftestResult::Escape(r)) => {
                    let escapes: Vec<Value> = r
                        .escapes()
                        .iter()
                        .map(|a| json!({"name": a.name, "target": a.target, "result": a.result}))
                        .collect();
                    let attempts: Vec<Value> = r
                        .attempts
                        .iter()
                        .map(|a| json!({"name": a.name, "blocked": a.blocked, "result": a.result}))
                        .collect();
                    let depth: Vec<Value> =
                        r.depth.iter().map(|a| json!({"name": a.name, "blocked": a.blocked})).collect();
                    let data = json!({"isolation": iso_v, "mode": format!("{iso:?}"), "attempts": attempts, "escapes": escapes, "depth": depth, "tokenChecked": true});
                    if escapes.is_empty() {
                        Probe::new(
                            CheckStatus::Pass,
                            format!("all {} escape attempts blocked ({iso:?})", r.attempts.len()),
                            data,
                            t,
                        )
                    } else {
                        Probe::new(
                            CheckStatus::Fail,
                            format!("{} of {} escape attempts were not blocked", escapes.len(), r.attempts.len()),
                            data,
                            t,
                        )
                    }
                }
                other => Probe::new(
                    CheckStatus::Error,
                    format!("the selftest wrote no escape report (exit {:?})", out.exit),
                    json!({"isolation": iso_v, "other": other.is_some(), "stderr": out.stderr.lines().take(5).collect::<Vec<_>>()}),
                    t,
                ),
            }
        }
        Err(e) => {
            Probe::new(CheckStatus::Error, format!("selftest failed: {e}"), json!({"mode": format!("{iso:?}")}), t)
        }
    }
}

/// The manifest of the probe plugin the cold-start test runs.
pub fn probe_manifest() -> Value {
    json!({
        "manifestVersion": 1,
        "id": "io.github.featherwolf.doctor-probe",
        "name": "Doctor probe",
        "version": "0.1.0",
        "description": "Measures the plugin runtime's cold start for bathys doctor",
        "authors": ["Featherwolf"],
        "license": "GPL-2.0-or-later",
        "api": "^1.1",
        "main": "main.js",
        "contributes": {},
        "permissions": []
    })
}

const PROBE_JS: &str =
    "// SPDX-License-Identifier: GPL-2.0-or-later\nglobalThis.__bathys.onInvoke(async () => ({}));\n";

/// Resident memory (KiB) of a process and all its descendants.
pub fn tree_rss_kib(proc_root: &Path, pid: u32) -> u64 {
    let mut total = 0;
    let mut stack = vec![pid];
    let mut seen = std::collections::BTreeSet::new();
    while let Some(p) = stack.pop() {
        if !seen.insert(p) {
            continue;
        }
        let base = proc_root.join(p.to_string());
        if let Some(st) = fsx::read_small(&base.join("status"), 1 << 20) {
            if let Some(kb) = st
                .lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.split_whitespace().next())
                .and_then(|v| v.parse::<u64>().ok())
            {
                total += kb;
            }
        }
        for t in fsx::list_dir(&base.join("task")) {
            if let Some(ch) = fsx::read_small(&base.join("task").join(t).join("children"), 1 << 20) {
                stack.extend(ch.split_whitespace().filter_map(|c| c.parse::<u32>().ok()));
            }
        }
    }
    total
}

/// HS7: start the probe plugin in the real sandbox `samples` times; time `init` → `ready` and
/// read the sandbox's resident memory once it is ready.
pub fn cold_start(cfg: &BinaryConfig) -> (Probe, Vec<Measurement>) {
    let t = Instant::now();
    if let Some(m) = binaries_missing(cfg) {
        return (Probe::new(CheckStatus::Error, m, json!({}), t), vec![]);
    }
    let iso = match choose_isolation(&cfg.sandbox_exec) {
        Ok(i) => i,
        Err(e) => {
            return (
                Probe::new(CheckStatus::Fail, format!("no sandbox can start here: {e}"), json!({"reason": e}), t),
                vec![],
            )
        }
    };
    let Ok(dir) = mkdtemp() else {
        return (Probe::new(CheckStatus::Error, "could not create a temporary directory", json!({}), t), vec![]);
    };
    let _ = std::fs::write(dir.path().join("main.js"), PROBE_JS);
    let _ = std::fs::write(dir.path().join("manifest.json"), probe_manifest().to_string());
    let precompiled = bathys_sandbox::precompile(&cfg.sandbox_exec, &cfg.runtime_wasm, &cfg.module_cache).ok();
    let spec = SandboxSpec {
        isolation: iso,
        precompiled: precompiled.clone(),
        ..SandboxSpec::new(dir.path(), &cfg.runtime_wasm, &cfg.sandbox_exec)
    };
    let opts = spawn_opts(cfg);
    let mut ms = Vec::new();
    let mut rss = Vec::new();
    let mut isolation = Value::Null;
    let mut errors = Vec::new();
    for _ in 0..cfg.cold_start_samples.max(1) {
        match one_start(&spec, &opts) {
            Ok((d, kib, rep)) => {
                ms.push(d.as_secs_f64() * 1000.0);
                rss.push(kib as f64 / 1024.0);
                isolation = rep;
            }
            Err(e) => {
                errors.push(e);
                break;
            }
        }
    }
    if ms.is_empty() {
        return (
            Probe::new(
                CheckStatus::Error,
                format!("the runtime did not start: {}", errors.join("; ")),
                json!({"errors": errors}),
                t,
            ),
            vec![],
        );
    }
    let m_ms = Measurement {
        id: "HS7.coldStart".into(),
        file: "runtime-cold-start.csv".into(),
        samples: ms.clone(),
        unit: "ms".into(),
    };
    let m_rss =
        Measurement { id: "HS7.rss".into(), file: "runtime-rss.csv".into(), samples: rss.clone(), unit: "MiB".into() };
    let p95 = m_ms.pct(95.0);
    let max_rss = rss.iter().copied().fold(0.0, f64::max);
    let ok = p95 <= 500.0 && max_rss <= 30.0;
    let data = json!({"samples": ms.len(), "p50Ms": m_ms.pct(50.0), "p95Ms": p95, "maxRssMiB": (max_rss * 10.0).round() / 10.0,
                      "precompiled": precompiled.is_some(), "isolation": isolation, "budget": {"coldStartP95Ms": 500, "perPluginMiB": 30}, "errors": errors});
    let observed = format!("cold start p95 {p95:.0} ms over {} starts, up to {max_rss:.1} MiB resident", ms.len());
    (Probe::new(if ok { CheckStatus::Pass } else { CheckStatus::Warn }, observed, data, t), vec![m_ms, m_rss])
}

fn one_start(spec: &SandboxSpec, opts: &SpawnOptions) -> Result<(Duration, u64, Value), String> {
    let child = bathys_sandbox::spawn_with(spec, opts).map_err(|e| e.to_string())?;
    let pid = child.id();
    let (mut stdin, stdout, stderr, mut process, report) = child.split();
    let rep = serde_json::to_value(&report).unwrap_or(Value::Null);
    let (tx, rx) = mpsc::channel::<String>();
    std::thread::spawn(move || {
        let r = BufReader::new(stdout);
        for line in r.split(b'\n') {
            let Ok(l) = line else { break };
            if tx.send(String::from_utf8_lossy(&l).into_owned()).is_err() {
                break;
            }
        }
    });
    std::thread::spawn(move || {
        let _ = std::io::copy(&mut { stderr }.take(1 << 20), &mut std::io::sink());
    });
    let init = json!({"t": "init", "manifest": probe_manifest(), "api": bathys_proto::HOST_API_VERSION_STR, "locale": "en",
                      "layers": {"l0": true, "l1": true, "l2": false, "l3": false}, "settings": {}, "memoryLimitMb": spec.memory_limit_mb});
    let start = Instant::now();
    let mut line = init.to_string();
    line.push('\n');
    stdin.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
    stdin.flush().map_err(|e| e.to_string())?;
    let deadline = start + Duration::from_secs(15);
    let ready = loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(l) => {
                let v: Value = serde_json::from_str(&l).unwrap_or(Value::Null);
                if v["t"] == "ready" {
                    break start.elapsed();
                }
                if v["t"] == "call" {
                    let id = v["id"].clone();
                    let r = json!({"t": "result", "id": id, "ok": false, "e": {"code": "EPERM", "message": "doctor probe"}});
                    let _ = stdin.write_all(format!("{r}\n").as_bytes());
                }
            }
            Err(_) => {
                let _ = process.kill();
                let _ = process.wait();
                return Err("no ready within 15 s".into());
            }
        }
    };
    let kib = tree_rss_kib(Path::new("/proc"), pid);
    let _ = stdin.write_all(b"{\"t\":\"shutdown\"}\n");
    drop(stdin);
    if process.wait_timeout(Duration::from_secs(5)).ok().flatten().is_none() {
        let _ = process.kill();
        let _ = process.wait();
    }
    Ok((ready, kib, rep))
}

fn http_get(host: &str, port: u16, path: &str, timeout: Duration) -> Option<(u16, Vec<u8>)> {
    use std::net::{SocketAddr, TcpStream};
    let addr: SocketAddr = format!("{host}:{port}").parse().ok()?;
    if !addr.ip().is_loopback() {
        return None;
    }
    let mut s = TcpStream::connect_timeout(&addr, timeout).ok()?;
    s.set_read_timeout(Some(timeout)).ok()?;
    s.set_write_timeout(Some(timeout)).ok()?;
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n").ok()?;
    let mut buf = Vec::new();
    let _ = (&mut s).take(4 << 20).read_to_end(&mut buf);
    let head_end = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let status = head.split_whitespace().nth(1)?.parse().ok()?;
    let mut body = buf[head_end + 4..].to_vec();
    if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        let mut out = Vec::new();
        let mut rest = &body[..];
        while let Some(eol) = rest.windows(2).position(|w| w == b"\r\n") {
            let n = usize::from_str_radix(String::from_utf8_lossy(&rest[..eol]).trim(), 16).ok()?;
            if n == 0 || rest.len() < eol + 2 + n {
                break;
            }
            out.extend_from_slice(&rest[eol + 2..eol + 2 + n]);
            rest = &rest[(eol + 4 + n).min(rest.len())..];
        }
        body = out;
    }
    Some((status, body))
}

/// L2-1 (with L2 on): is Steam's DevTools endpoint reachable on loopback, which browser it is,
/// and is the `SharedJSContext` target there. Only `/json/version` and `/json` are read; no
/// WebSocket is opened, and no URL, id or page title is recorded.
pub fn cdp(cfg: &BinaryConfig, facts: &Facts) -> Probe {
    let t = Instant::now();
    match cfg.l2_on {
        Some(true) => {}
        Some(false) => {
            return Probe::new(
                CheckStatus::Skip,
                "L2 is off (layers.l2 is false): the debug port is not used",
                json!({"l2": false}),
                t,
            )
        }
        None => {
            return Probe::new(
                CheckStatus::Skip,
                "L2 state unknown (hostd not reachable and no state.json): not probed",
                json!({"l2": null}),
                t,
            )
        }
    }
    let flags = facts.data.get("steam").and_then(|s| s["webhelper"]["flags"].as_array().cloned()).unwrap_or_default();
    let p8080 = facts.s.port8080.clone();
    let base = json!({"l2": true, "port8080": p8080, "webhelperFlags": flags});
    let (host, port) = (&cfg.cdp.0, cfg.cdp.1);
    let Some((st, body)) = http_get(host, port, "/json/version", Duration::from_secs(3)) else {
        let mut d = base;
        d["reachable"] = json!(false);
        let status = if facts.s.steam_running { CheckStatus::Fail } else { CheckStatus::Na };
        return Probe::new(status, "the DevTools endpoint did not answer on loopback", d, t);
    };
    let ver: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let targets = http_get(host, port, "/json", Duration::from_secs(3))
        .filter(|(s, _)| *s == 200)
        .and_then(|(_, b)| bathys_steam::cdp::target::parse_targets(&b).ok())
        .unwrap_or_default();
    let shared =
        targets.iter().any(|tg| tg.title == "SharedJSContext" && tg.url.starts_with("https://steamloopback.host"));
    let mut d = base;
    d["reachable"] = json!(st == 200);
    d["browser"] = ver["Browser"].clone();
    d["protocolVersion"] = ver["Protocol-Version"].clone();
    d["targets"] = json!(targets.len());
    d["pageTargets"] = json!(targets.iter().filter(|t| t.target_type == "page").count());
    d["sharedJsContext"] = json!(shared);
    let loopback_only = p8080 == "loopback";
    let status = if st == 200 && shared && loopback_only {
        CheckStatus::Pass
    } else if st == 200 && !loopback_only {
        CheckStatus::Fail
    } else {
        CheckStatus::Warn
    };
    Probe::new(
        status,
        format!(
            "DevTools on {port}: {} target(s), SharedJSContext {}, listener {p8080}",
            targets.len(),
            if shared { "found" } else { "not found" }
        ),
        d,
        t,
    )
}

/// L0-5 and L1-5: gamescope's root atoms on the session's X display, its private Wayland
/// globals (action binding, control) and the root size. Read only: nothing is armed or set.
/// App ids are recorded only with `includeGameNames`.
pub fn gamescope(cfg: &BinaryConfig, env: &Env, facts: &Facts, include_game_names: bool) -> Probe {
    use bathys_system::gamescope::session::GamescopeSession;
    let t = Instant::now();
    let mut vars = std::collections::HashMap::new();
    if let Some(d) = env.runtime_dir.as_ref() {
        vars.insert("XDG_RUNTIME_DIR".to_owned(), env.p(d).to_string_lossy().into_owned());
    }
    // The session's environment file where bathys-proto's `Paths` puts it (§2), in the root.
    let env_file = crate::facts::gamescope_environment_file(env).map(|f| env.p(f));
    let session = GamescopeSession::detect_with(&vars, env_file.as_deref());
    // X display names are global to the machine: a test's fake system root only reaches the
    // display it names in `x_display`, never one the real machine happens to run.
    let real = env.is_real();
    let display = cfg
        .x_display
        .clone()
        .or_else(|| session.as_ref().and_then(|s| s.x_display.clone()).filter(|_| real))
        .or_else(|| facts.s.gamescope_x.clone().filter(|_| real && facts.s.gamescope_x_live == Some(true)))
        .or_else(|| env.var("DISPLAY").map(str::to_owned).filter(|_| real && facts.s.mode == "game"));
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(r) => r,
        Err(e) => return Probe::new(CheckStatus::Error, format!("no runtime: {e}"), json!({}), t),
    };
    let to = Duration::from_secs(3);
    let wayland = session
        .as_ref()
        .and_then(GamescopeSession::wayland_socket)
        .and_then(|sock| rt.block_on(bathys_system::gamescope::wayland::probe_wayland(&sock, to)).ok());
    let root = display
        .clone()
        .and_then(|d| rt.block_on(bathys_system::gamescope::x11::with_x11(Some(d), to, |x| x.root_state())).ok());
    // A stopped server must not keep the doctor waiting (with_x11 has already given up on it).
    rt.shutdown_timeout(Duration::from_secs(1));
    let size = display.as_deref().and_then(crate::facts::x_root_size);
    let is_gs = root.as_ref().is_some_and(|r| r.is_gamescope());
    let action = wayland.as_ref().and_then(|w| w.action_binding);
    let control = wayland.as_ref().and_then(|w| w.control);
    let mut data = json!({
        "session": session.is_some(),
        "display": display.is_some(),
        "rootIsGamescope": is_gs,
        "rootSize": size.map(|(w, h)| json!({"width": w, "height": h})),
        "actionBinding": action.is_some(),
        "actionBindingVersion": action,
        "controlVersion": control,
        // Under a `version` key: a dotted four-part version there is not an address (§10.1).
        "gamescope": {"version": facts.s.gamescope_version},
    });
    if let Some(r) = &root {
        data["focusedAppPresent"] = json!(r.focused_app.is_some_and(|a| a != 0));
        data["focusableApps"] = json!(r.focusable_apps.len());
        data["focusableWindows"] = json!(r.focusable_windows.len());
        data["xwaylandServerId"] = json!(r.xwayland_server_id.is_some());
        data["gamescopePidAtom"] = json!(r.gamescope_pid.is_some());
        data["displayIsExternal"] = json!(r.display_is_external);
        data["look"] = json!(r.look_g22.is_some() || r.look_pq.is_some());
        if include_game_names {
            data["focusedAppid"] = json!(r.focused_app);
        }
    }
    // gamescope's rule for the interactive overlay: width >= root width or STEAM_INPUT_FOCUS
    // (3.16.30.2, 3.16.31, 3.17.0); the overlay uses both, so knowing the root size is enough.
    if is_gs {
        let sz = size.map(|(w, h)| format!("{w}x{h}")).unwrap_or_else(|| "?".into());
        Probe::new(
            CheckStatus::Pass,
            format!("gamescope root {sz}, action binding {}", if action.is_some() { "offered" } else { "not offered" }),
            data,
            t,
        )
    } else if facts.s.mode != "game" && cfg.x_display.is_none() {
        Probe::new(CheckStatus::Na, "not in Game Mode: run again from Game Mode", data, t)
    } else if root.is_some() {
        Probe::new(CheckStatus::Fail, "the X root has no gamescope atoms", data, t)
    } else {
        Probe::new(CheckStatus::Fail, "gamescope's X display could not be reached", data, t)
    }
}

/// Home's memory budget in [`home_memory`] (the renderer budget L1-12 proposes).
pub const HOME_BUDGET_MIB: f64 = 200.0;

/// Does `bathys-overlay` with these arguments (without the program) run Home? It decides as the
/// overlay's own argument parser does: the first `--mode` (or `--mode=`) counts, only `overlay`
/// makes it the overlay window, and without one it is Home.
fn runs_home(args: &[&str]) -> bool {
    for (i, a) in args.iter().enumerate() {
        if *a == "--mode" {
            return args.get(i + 1) != Some(&"overlay");
        }
        if let Some(v) = a.strip_prefix("--mode=") {
            return v != "overlay";
        }
    }
    true
}

/// SO5: Home's resident memory with its children while it runs. Home is `bathys-home`, or
/// `bathys-overlay` in Home mode ([`runs_home`]: `--mode home`, or no `--mode` at all); the
/// command line is read only to find it and is never recorded.
pub fn home_memory(env: &Env) -> Probe {
    let t = Instant::now();
    let proc = env.p("/proc");
    let mut homes = Vec::new();
    for name in fsx::list_dir(&proc) {
        let Ok(pid) = name.parse::<u32>() else { continue };
        let Some(comm) = fsx::read_small(&proc.join(&name).join("comm"), 4096) else { continue };
        let comm = comm.trim_end();
        if comm != "bathys-overlay" && comm != "bathys-home" {
            continue;
        }
        let cmd = fsx::read_small(&proc.join(&name).join("cmdline"), 64 * 1024).unwrap_or_default();
        let args: Vec<&str> = cmd.split('\0').filter(|a| !a.is_empty()).collect();
        let home = comm == "bathys-home"
            || args.first().is_some_and(|a| a.ends_with("/bathys-home"))
            || runs_home(args.get(1..).unwrap_or_default());
        if home {
            homes.push(pid);
        }
    }
    if homes.is_empty() {
        return Probe::new(
            CheckStatus::Skip,
            "Home is not running: open Bathysphere Tester and run this check again",
            json!({"running": false}),
            t,
        );
    }
    // A Home started inside another (a launcher wrapper) counts once: the largest tree.
    let mib = homes.iter().map(|p| tree_rss_kib(&proc, *p)).max().unwrap_or(0) as f64 / 1024.0;
    let mib = (mib * 10.0).round() / 10.0;
    let data = json!({"running": true, "processes": homes.len(), "rssMiB": mib, "budgetMiB": HOME_BUDGET_MIB});
    let status = if mib <= HOME_BUDGET_MIB { CheckStatus::Pass } else { CheckStatus::Warn };
    Probe::new(status, format!("Home uses {mib:.1} MiB resident with its children"), data, t)
}

/// L1-13 (automatic part): is the Home shortcut in any `shortcuts.vdf` (read only)?
pub fn home_shortcut(cfg: &BinaryConfig, env: &Env) -> Probe {
    let t = Instant::now();
    let roots = bathys_steam::paths::discover_roots(&env.p(&env.home));
    if roots.is_empty() {
        return Probe::new(CheckStatus::Na, "no Steam install found", json!({"steamRoots": 0}), t);
    }
    let overlay = cfg.prefix.join("bin/bathys-overlay");
    let mut files = 0;
    let mut ours = 0;
    let mut by_exe = 0;
    let mut exe_matches_install = false;
    let mut errors = 0;
    let mut seen = std::collections::BTreeSet::new();
    for r in &roots {
        let canon = std::fs::canonicalize(&r.path).unwrap_or_else(|_| r.path.clone());
        if !seen.insert(canon) {
            continue;
        }
        for acc in bathys_steam::users::userdata_accounts(r) {
            let f = r.shortcuts_vdf(acc);
            if !f.is_file() {
                continue;
            }
            files += 1;
            match bathys_steam::shortcuts::ShortcutsFile::load(&f) {
                Ok(sf) => {
                    for s in sf.list() {
                        let exe = s.exe.trim_matches('"');
                        let home_exe = exe.ends_with("/bathys-overlay") || exe.ends_with("/bathys-home");
                        if s.owner_key.as_deref() == Some(bathys_steam::shortcuts::HOME_KEY) {
                            ours += 1;
                            exe_matches_install |= Path::new(exe) == env.p(&overlay) || Path::new(exe) == overlay;
                        } else if home_exe {
                            by_exe += 1;
                        }
                    }
                }
                Err(_) => errors += 1,
            }
        }
    }
    let data = json!({"shortcutsFiles": files, "ownedHomeShortcuts": ours, "addedByHand": by_exe, "exeMatchesInstall": exe_matches_install, "unreadable": errors});
    if ours + by_exe > 0 {
        Probe::new(
            CheckStatus::Pass,
            format!("Home shortcut present ({} written by Bathysphere, {} added by hand)", ours, by_exe),
            data,
            t,
        )
    } else {
        Probe::new(
            CheckStatus::Warn,
            "no Home shortcut yet: run `bathys home add` with Steam closed, or add bathys-home in desktop Steam",
            data,
            t,
        )
    }
}

/// Steam's debug flag in a Steam root this home leads to (`<root>/.cef-enable-remote-debugging`,
/// logical paths), the one manifest entry that may be outside the home folder: hostd records the
/// flag at the resolved root, which is outside the home folder's path when `~/.local/share/Steam`
/// links to another drive (an SD card) or when HOME itself is reached through a link
/// (`/home/<user>` to `/var/home/<user>`), and uninstall.sh removes it there too.
pub fn steam_flag_paths(env: &Env) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut add = |f: PathBuf| {
        if !out.contains(&f) {
            out.push(f);
        }
    };
    for r in bathys_steam::paths::discover_roots(&env.p(&env.home)) {
        for d in std::iter::once(&r.path).chain(&r.aliases) {
            for dir in [env.logical(d), env.logical(&std::fs::canonicalize(d).unwrap_or_else(|_| d.clone()))] {
                add(dir.join(bathys_steam::cdp::flag::DEBUG_FLAG_FILE));
            }
        }
    }
    // Where hostd itself puts the flag (any existing Steam folder, also one Steam has not filled
    // yet); the state folder only names its record, which is not read here.
    let state = env.p(env.home.join(".local/state"));
    for l in bathys_steam::cdp::flag::DebugFlag::new(env.p(&env.home), &state).locations() {
        add(env.logical(&l.path));
    }
    out
}

/// A plain absolute path, as uninstall.sh takes one: no empty, `.` or `..` part and no trailing
/// `/`, so what it names is where it is written (`/home/deck/../../etc` is not in the home folder).
fn plain_path(p: &str) -> bool {
    p.starts_with('/') && !p.ends_with('/') && p[1..].split('/').all(|c| !c.is_empty() && c != "." && c != "..")
}

/// K1 (automatic part): the install's files, unit and install manifest.
pub fn install(cfg: &BinaryConfig, env: &Env, facts: &Facts) -> Probe {
    let t = Instant::now();
    let bins: BTreeMap<&str, bool> = ["bathys", "bathys-hostd", "bathys-sandbox", "bathys-overlay"]
        .iter()
        .map(|b| (*b, cfg.prefix.join("bin").join(b).is_file()))
        .collect();
    let runtime = cfg.prefix.join("share/bathysphere/runtime.wasm").is_file();
    let unit_file = env.p(env.config_home().join("systemd/user/bathysphere-hostd.service")).is_file();
    let unit = facts.s.units.get("user:bathysphere-hostd.service").cloned();
    let enabled = unit.as_ref().map(|u| u.3 == "enabled");
    let manifest = cfg.state_dir.join("install-manifest.json");
    let entries = crate::install_manifest::read(&manifest);
    let home = env.home.to_string_lossy().into_owned();
    let rt = env.runtime_dir.as_ref().map(|r| r.to_string_lossy().into_owned());
    let not_in_home: Vec<&str> = entries
        .as_ref()
        .map(|e| {
            e.iter()
                .filter_map(crate::install_manifest::Entry::path)
                .filter(|p| {
                    !(plain_path(p)
                        && (p.starts_with(&format!("{home}/"))
                            || rt.as_ref().is_some_and(|r| p.starts_with(&format!("{r}/")))))
                })
                .collect()
        })
        .unwrap_or_default();
    let flags = if not_in_home.is_empty() { Vec::new() } else { steam_flag_paths(env) };
    let (flag_elsewhere, outside): (Vec<&str>, Vec<&str>) =
        not_in_home.into_iter().partition(|p| plain_path(p) && flags.iter().any(|f| f == Path::new(p)));
    let outside: Vec<String> = outside.into_iter().map(|p| env.tilde(Path::new(p))).collect();
    let data = json!({"binaries": bins, "runtimeWasm": runtime, "unitFile": unit_file, "unitEnabled": enabled,
                      "installManifest": entries.as_ref().map(|e| e.len()), "entriesOutsideHome": outside,
                      "steamDebugFlagsElsewhere": flag_elsewhere.len()});
    let all_bins = bins.values().all(|b| *b);
    if !all_bins && !unit_file {
        return Probe::new(CheckStatus::Fail, "Bathysphere is not installed in ~/.local/lib/bathysphere", data, t);
    }
    let ok = all_bins && runtime && unit_file && enabled == Some(true) && entries.is_some() && outside.is_empty();
    let missing: Vec<&str> = bins.iter().filter(|(_, v)| !**v).map(|(k, _)| *k).collect();
    let mut why = Vec::new();
    if !missing.is_empty() {
        why.push(format!("missing {}", missing.join(", ")));
    }
    if !runtime {
        why.push("no runtime.wasm".into());
    }
    if enabled != Some(true) {
        why.push("unit not enabled".into());
    }
    if entries.is_none() {
        why.push("no install manifest".into());
    }
    if !outside.is_empty() {
        why.push(format!("{} manifest entries outside your home folder", outside.len()));
    }
    if ok {
        Probe::new(
            CheckStatus::Pass,
            if flag_elsewhere.is_empty() {
                "installed: binaries, runtime, enabled unit, manifest lists only home paths".to_owned()
            } else {
                "installed: binaries, runtime, enabled unit, manifest lists only home paths and Steam's debug flag where a Steam folder this home leads to really is".to_owned()
            },
            data,
            t,
        )
    } else {
        Probe::new(CheckStatus::Fail, why.join("; "), data, t)
    }
}

/// HS1 (automatic part): hostd's unit state, its socket, and the gamescope environment file.
pub fn hostd(cfg: &BinaryConfig, facts: &Facts) -> Probe {
    let t = Instant::now();
    let unit = facts.s.units.get("user:bathysphere-hostd.service").cloned();
    let active = unit.as_ref().map(|u| u.1.clone());
    let data = json!({"unitActive": active, "unitLoad": unit.as_ref().map(|u| u.0.clone()), "socketAnswered": cfg.hostd_reachable,
                      "mode": facts.s.mode, "gamescopeEnvironmentFile": facts.data.get("gamescope").map(|g| g["environmentFile"]["exists"].clone())});
    match (active.as_deref(), cfg.hostd_reachable) {
        (Some("active"), Some(false)) => {
            Probe::new(CheckStatus::Warn, "the unit is active but hostd did not answer on its socket", data, t)
        }
        (Some("active"), _) | (_, Some(true)) => {
            Probe::new(CheckStatus::Pass, format!("hostd runs ({} mode)", facts.s.mode), data, t)
        }
        (Some(a), _) => Probe::new(CheckStatus::Fail, format!("bathysphere-hostd.service is {a}"), data, t),
        (None, _) => Probe::new(CheckStatus::Fail, "bathysphere-hostd.service is not known to systemd --user", data, t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles() {
        let m = Measurement {
            id: "x".into(),
            file: "x.csv".into(),
            samples: vec![5.0, 1.0, 3.0, 2.0, 4.0],
            unit: "ms".into(),
        };
        assert_eq!((m.pct(50.0), m.pct(95.0), m.pct(99.0)), (3.0, 5.0, 5.0));
        assert!(m.csv().starts_with("sample,ms\n1,5\n"));
        assert!(bathys_proto::Manifest::from_value(&probe_manifest()).is_ok(), "the probe manifest is valid");
        assert_eq!(http_get("192.0.2.1", 80, "/", Duration::from_millis(10)), None, "only loopback");
    }

    #[test]
    fn k1_accepts_the_debug_flag_in_a_steam_root_on_another_drive() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        let mk = |rel: &str, body: &str| {
            let f = root.join(rel);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, body).unwrap();
        };
        let prefix = root.join("home/deck/.local/lib/bathysphere");
        for b in ["bathys", "bathys-hostd", "bathys-sandbox", "bathys-overlay"] {
            mk(&format!("home/deck/.local/lib/bathysphere/bin/{b}"), "");
        }
        mk("home/deck/.local/lib/bathysphere/share/bathysphere/runtime.wasm", "");
        mk("home/deck/.config/systemd/user/bathysphere-hostd.service", "[Unit]\n");
        // Steam lives on the SD card; ~/.local/share/Steam links there.
        mk("run/media/deck/sd/Steam/steam.sh", "");
        mk("run/media/deck/sd/Other/steam.sh", "");
        std::fs::create_dir_all(root.join("home/deck/.local/share")).unwrap();
        std::os::unix::fs::symlink(root.join("run/media/deck/sd/Steam"), root.join("home/deck/.local/share/Steam"))
            .unwrap();
        let state = root.join("home/deck/.local/state/bathysphere");
        std::fs::create_dir_all(&state).unwrap();
        let env = Env::fake(&root, "/home/deck", "deck", 1000, std::sync::Arc::new(crate::env::ScriptedRunner::new()));
        let mut facts = Facts::default();
        facts.s.units.insert(
            "user:bathysphere-hostd.service".into(),
            ("loaded".into(), "active".into(), "running".into(), "enabled".into()),
        );
        let cfg = BinaryConfig {
            sandbox_exec: prefix.join("bin/bathys-sandbox"),
            runtime_wasm: prefix.join("share/bathysphere/runtime.wasm"),
            module_cache: root.join("cache"),
            prefix: prefix.clone(),
            state_dir: state.clone(),
            cold_start_samples: 1,
            sandbox: false,
            cgroup_scope: false,
            cdp: ("127.0.0.1".into(), 1),
            l2_on: None,
            x_display: None,
            hostd_reachable: None,
        };
        let run = |entries: &[&str]| {
            let v: Vec<Value> = entries.iter().map(|p| json!({"path": p})).collect();
            std::fs::write(state.join("install-manifest.json"), serde_json::to_string(&v).unwrap()).unwrap();
            install(&cfg, &env, &facts)
        };
        let home_only = [
            "/home/deck/.local/lib/bathysphere/bin/bathys",
            "/home/deck/.local/share/Steam/.cef-enable-remote-debugging",
        ];
        assert_eq!(run(&home_only).status, CheckStatus::Pass);
        // hostd records the flag at the resolved root (an SD card): that entry is Bathysphere's.
        let p = run(&[
            "/home/deck/.local/lib/bathysphere/bin/bathys",
            "/run/media/deck/sd/Steam/.cef-enable-remote-debugging",
        ]);
        assert_eq!(p.status, CheckStatus::Pass, "{}", p.observed);
        // L1-13 with no shortcut yet: the warning names the command the CLI has (the VM device test's finding 1)
        let h = home_shortcut(&cfg, &env);
        assert_eq!(h.status, CheckStatus::Warn, "{}", h.observed);
        assert!(h.observed.contains("`bathys home add`"), "{}", h.observed);
        assert_eq!(p.data["steamDebugFlagsElsewhere"], 1);
        assert!(p.observed.contains("debug flag"), "{}", p.observed);
        // hostd writes the flag in Flatpak Steam's data folder as soon as it exists, before Steam
        // has filled it (here: the Flatpak's data moved to the card and linked back).
        std::fs::create_dir_all(root.join("run/media/deck/sd/flatpak/data/Steam")).unwrap();
        std::fs::create_dir_all(root.join("home/deck/.var/app")).unwrap();
        std::os::unix::fs::symlink(
            root.join("run/media/deck/sd/flatpak"),
            root.join("home/deck/.var/app/com.valvesoftware.Steam"),
        )
        .unwrap();
        let p = run(&[
            "/home/deck/.local/lib/bathysphere/bin/bathys",
            "/run/media/deck/sd/flatpak/data/Steam/.cef-enable-remote-debugging",
        ]);
        assert_eq!(p.status, CheckStatus::Pass, "every place hostd writes the flag: {}", p.observed);
        // Anything else outside the home folder still fails: another file in that root, the flag
        // of a Steam folder this home does not lead to, a flag-named file anywhere else.
        for bad in [
            "/run/media/deck/sd/Steam/steam.sh",
            "/run/media/deck/sd/Other/.cef-enable-remote-debugging",
            "/run/media/deck/sd/.cef-enable-remote-debugging",
            "/etc/.cef-enable-remote-debugging",
            // Written under the home folder but leading out of it (uninstall.sh refuses these).
            "/home/deck/../../etc/passwd",
            "/home/deck/.local/share/Steam/../../../../run/media/deck/sd/Steam/steam.sh",
            "/run/media/deck/sd/Steam/./.cef-enable-remote-debugging",
        ] {
            let p = run(&["/home/deck/.local/lib/bathysphere/bin/bathys", bad]);
            assert_eq!(p.status, CheckStatus::Fail, "{bad}");
            assert!(p.observed.contains("1 manifest entries outside your home folder"), "{bad}: {}", p.observed);
        }
        // HOME reached through a link (/home/lnk -> /var/home/lnk, as on Fedora Atomic systems):
        // hostd records the flag under the resolved home, which is the same drive.
        mk("var/home/lnk/.local/share/Steam/steam.sh", "");
        mk("var/home/lnk/.config/systemd/user/bathysphere-hostd.service", "[Unit]\n");
        std::os::unix::fs::symlink("../var/home/lnk", root.join("home/lnk")).unwrap();
        let env = Env::fake(&root, "/home/lnk", "lnk", 1000, std::sync::Arc::new(crate::env::ScriptedRunner::new()));
        let v = json!([{"path": "/home/lnk/.local/lib/bathysphere"}, {"path": "/var/home/lnk/.local/share/Steam/.cef-enable-remote-debugging"}]);
        std::fs::write(state.join("install-manifest.json"), v.to_string()).unwrap();
        let p = install(&cfg, &env, &facts);
        assert_eq!(
            (p.status, p.data["steamDebugFlagsElsewhere"].clone()),
            (CheckStatus::Pass, json!(1)),
            "{}",
            p.observed
        );
        assert!(!p.observed.contains("another drive"), "the resolved home is not another drive: {}", p.observed);
    }

    #[test]
    fn home_memory_finds_home_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let proc = |pid: u32, comm: &str, cmd: &[&str], kb: u64, children: &str| {
            let d = root.join(format!("proc/{pid}"));
            std::fs::create_dir_all(d.join(format!("task/{pid}"))).unwrap();
            std::fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(d.join("cmdline"), cmd.iter().map(|a| format!("{a}\0")).collect::<String>()).unwrap();
            std::fs::write(d.join("status"), format!("Name:\t{comm}\nVmRSS:\t{kb} kB\n")).unwrap();
            std::fs::write(d.join(format!("task/{pid}/children")), children).unwrap();
        };
        let env = Env::fake(root, "/home/deck", "deck", 1000, std::sync::Arc::new(crate::env::ScriptedRunner::new()));
        std::fs::create_dir_all(root.join("proc")).unwrap();
        assert_eq!(home_memory(&env).status, CheckStatus::Skip, "not running");
        // The overlay (not Home) and an unrelated process do not count.
        proc(
            10,
            "bathys-overlay",
            &["/home/deck/.local/lib/bathysphere/bin/bathys-overlay", "--mode", "overlay"],
            90_000,
            "",
        );
        proc(11, "steam", &["steam"], 500_000, "");
        assert_eq!(home_memory(&env).status, CheckStatus::Skip);
        proc(
            20,
            "bathys-overlay",
            &["/home/deck/.local/lib/bathysphere/bin/bathys-overlay", "--mode", "home", "--tester"],
            100_000,
            "21",
        );
        proc(21, "helper", &["helper"], 2_400, "");
        let p = home_memory(&env);
        assert_eq!(p.status, CheckStatus::Pass, "{}", p.observed);
        assert_eq!(p.data["rssMiB"], 100.0, "Home and its child: {}", p.data);
        assert!(!p.data.to_string().contains("tester") && !p.data.to_string().contains("/home/"), "no command line");
        proc(20, "bathys-overlay", &["bathys-overlay", "--mode", "home"], 300_000, "");
        assert_eq!(home_memory(&env).status, CheckStatus::Warn);
        // The mode is decided the way bathys-overlay decides it: the first --mode, else Home (the
        // shortcut a user adds in desktop Steam passes nothing).
        let _ = std::fs::remove_dir_all(root.join("proc/20"));
        let _ = std::fs::remove_dir_all(root.join("proc/21"));
        proc(30, "bathys-overlay", &["/home/deck/.local/lib/bathysphere/bin/bathys-overlay"], 80_000, "");
        let p = home_memory(&env);
        assert_eq!(
            (p.status, p.data["rssMiB"].clone()),
            (CheckStatus::Pass, json!(78.1)),
            "no --mode is Home: {}",
            p.observed
        );
        let _ = std::fs::remove_dir_all(root.join("proc/30"));
        proc(31, "bathys-overlay", &["bathys-overlay", "--mode=overlay", "--mode", "home"], 80_000, "");
        proc(32, "bathys-overlay", &["bathys-overlay", "--mode", "--start-hidden"], 50_000, "");
        let p = home_memory(&env);
        assert_eq!(p.data["processes"], 1, "the first --mode decides: {}", p.data);
        assert_eq!(p.data["rssMiB"], 48.8, "{}", p.data);
    }

    #[test]
    fn rss_of_this_process() {
        assert!(tree_rss_kib(Path::new("/proc"), std::process::id()) > 0);
    }
}
