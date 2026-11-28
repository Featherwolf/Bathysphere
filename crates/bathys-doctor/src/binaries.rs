// SPDX-License-Identifier: GPL-2.0-or-later
//! Kit v1 probes that need Bathysphere's own binaries or a running session (SPEC §10.1):
//! the sandbox escape selftest under a per-run token, runtime cold start and memory, CDP
//! reachability (only while L2 is on), gamescope's atoms and action binding, the Home shortcut,
//! the install and hostd's unit.
//!
//! None of them changes a setting or writes outside a fresh `mkdtemp("/tmp/bathys-XXXXXXXX")`
//! directory and the module cache hostd uses (`cache/modules/`). Hardware writes are not here:
//! only hostd calls hardware backends (SPEC §1), so kit v1's read-set-restore check runs in
//! hostd's `doctor.run`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use bathys_proto::doctor::CheckStatus;
use bathys_sandbox::{
    probe as sbprobe, Isolation, SandboxSpec, Selftest, SelftestParams, SelftestResult, SpawnOptions,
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
    if cfg.cgroup_scope {
        SpawnOptions::default()
    } else {
        SpawnOptions { scope: std::sync::Arc::new(bathys_sandbox::NoScope), ..SpawnOptions::default() }
    }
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
    let session = GamescopeSession::detect_with(&vars);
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
        "gamescopeVersion": facts.s.gamescope_version,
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
            "no Home shortcut yet: run `bathys home install` with Steam closed, or add bathys-home in desktop Steam",
            data,
            t,
        )
    }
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
    let outside: Vec<String> = entries
        .as_ref()
        .map(|e| {
            e.iter()
                .filter_map(crate::install_manifest::Entry::path)
                .filter(|p| {
                    !(p.starts_with(&format!("{home}/"))
                        || rt.as_ref().is_some_and(|r| p.starts_with(&format!("{r}/"))))
                })
                .map(|p| env.tilde(Path::new(p)))
                .collect()
        })
        .unwrap_or_default();
    let data = json!({"binaries": bins, "runtimeWasm": runtime, "unitFile": unit_file, "unitEnabled": enabled,
                      "installManifest": entries.as_ref().map(|e| e.len()), "entriesOutsideHome": outside});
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
            "installed: binaries, runtime, enabled unit, manifest lists only home paths",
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
    fn rss_of_this_process() {
        assert!(tree_rss_kib(Path::new("/proc"), std::process::id()) > 0);
    }
}
