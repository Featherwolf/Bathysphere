// SPDX-License-Identifier: GPL-2.0-or-later
//! The host side of the media worker: what hostd links (feature `client`, native only).
//!
//! A [`MediaWorker`] owns at most one `bathys-sandbox --media` process (§2: started on demand,
//! stopped after 60 s idle) and sends it one image at a time (§5.1: "One image at a time").
//!
//! - **Start**: on the first request, through [`bathys_sandbox::spawn_with`] with
//!   [`SandboxSpec::media_worker`] (192 MiB linear memory, `MemoryMax=256M` scope, the same
//!   isolation as plugins). media.wasm is precompiled once into the cache dir when one is
//!   configured.
//! - **Requests**: [`MediaWorker::request`] refuses inputs over 10 MiB without sending them
//!   (a frame over 10 MiB would end the worker), writes the frame from a writer thread and
//!   waits for the result with a host-side deadline. The worker itself bounds every image to 2 s
//!   of CPU time on its wasm thread and 10 s of wall time ([`RUNAWAY_WALL_LIMIT`]) and answers
//!   status 2 on a trap or timeout; the deadline is longer than that wall-clock bound (it starts
//!   earlier, when the frame is queued), so it only catches a wedged process.
//! - **Checks**: every result header is checked like bathys-sandbox checks it, and every
//!   encoded image is checked structurally (PNG signature, IHDR first with the announced size,
//!   IEND last; or a simple `VP8 ` WebP with the announced size) before it is returned, so a
//!   worker that misbehaves is treated as crashed instead of trusted.
//! - **Failures**: a refused (1) or failed (2) image is a normal answer and the worker goes on.
//!   A timeout, a malformed result or the worker dying kills it; the next request starts a
//!   fresh one. A request whose frame could not even be delivered (the worker had died) is
//!   retried once on a fresh worker. After `max_crashes` crashes within `crash_window` the
//!   client refuses requests for `cooldown` ([`MediaError::Unavailable`]), so a crash loop
//!   cannot keep restarting sandboxes.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{ChildStderr, ChildStdin, ChildStdout};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use bathys_sandbox::{
    parse_stderr_line, Isolation, IsolationReport, Precompiled, SandboxProcess, SandboxSpec, SpawnOptions, StderrLine,
    RUNAWAY_WALL_LIMIT,
};

use crate::frame::{frame_header, Format, Request, ResultHeader, Status, RESULT_HEADER_LEN};

/// Default host-side deadline for one image. The worker's own bound is 2 s of CPU time and at most
/// [`RUNAWAY_WALL_LIMIT`] (10 s) of wall time from the end of the frame; this deadline starts when
/// the frame is queued, so it leaves 5 s for the frame to reach a throttled worker and for its
/// status-2 answer to come back. Were it no longer than the worker's bound, a slow image on a busy
/// device would be a timeout (the worker killed, a crash counted) instead of a placeholder.
pub const DEFAULT_REQUEST_TIMEOUT: Duration = Duration::from_secs(RUNAWAY_WALL_LIMIT.as_secs() + 5);
/// §2: the worker is stopped after 60 s idle.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Receives the worker's stderr lines.
pub type StderrHook = Arc<dyn Fn(&str) + Send + Sync>;

/// How hostd configures the worker.
#[derive(Clone)]
pub struct MediaConfig {
    /// The `bathys-sandbox` binary.
    pub exec: PathBuf,
    /// media.wasm (`$prefix/share/bathysphere/media.wasm`).
    pub media_wasm: PathBuf,
    /// An empty directory, bound read-only at `/plugin`.
    pub empty_dir: PathBuf,
    /// Precompile cache (§5.1; a private 0700 directory). `None`: the worker compiles
    /// media.wasm itself at every start.
    pub cache_dir: Option<PathBuf>,
    /// Full or NoBwrap, as chosen by hostd's probe (never none).
    pub isolation: Isolation,
    /// Launch options (bwrap path, cgroup scope runner, probes). Keep one per hostd so the
    /// scope runner's refusal memory is shared.
    pub spawn: SpawnOptions,
    /// Host-side deadline per image.
    pub request_timeout: Duration,
    /// Stop the worker after this long without a request.
    pub idle_timeout: Duration,
    /// Extra time for the first request of a worker that compiles media.wasm itself (no
    /// precompiled module: no cache dir, or precompiling failed).
    pub compile_allowance: Duration,
    /// Crashes (deaths, timeouts, malformed results) tolerated within `crash_window`.
    pub max_crashes: u32,
    /// Window for `max_crashes`.
    pub crash_window: Duration,
    /// How long requests are refused once the crash limit is hit.
    pub cooldown: Duration,
    /// Receives every stderr line of the worker (already one line, control characters
    /// replaced, at most 512 chars), for hostd's log.
    pub on_stderr: Option<StderrHook>,
}

impl std::fmt::Debug for MediaConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaConfig")
            .field("exec", &self.exec)
            .field("media_wasm", &self.media_wasm)
            .field("empty_dir", &self.empty_dir)
            .field("cache_dir", &self.cache_dir)
            .field("isolation", &self.isolation)
            .field("request_timeout", &self.request_timeout)
            .field("idle_timeout", &self.idle_timeout)
            .finish_non_exhaustive()
    }
}

impl MediaConfig {
    /// Defaults: 10 s per image, 60 s idle stop, 5 crashes in 10 minutes then a 60 s pause,
    /// the default spawn options (systemd-run scope, bwrap from `PATH`).
    pub fn new(
        exec: impl Into<PathBuf>,
        media_wasm: impl Into<PathBuf>,
        empty_dir: impl Into<PathBuf>,
        isolation: Isolation,
    ) -> MediaConfig {
        MediaConfig {
            exec: exec.into(),
            media_wasm: media_wasm.into(),
            empty_dir: empty_dir.into(),
            cache_dir: None,
            isolation,
            spawn: SpawnOptions::default(),
            request_timeout: DEFAULT_REQUEST_TIMEOUT,
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            compile_allowance: Duration::from_secs(60),
            max_crashes: 5,
            crash_window: Duration::from_secs(600),
            cooldown: Duration::from_secs(60),
            on_stderr: None,
        }
    }
}

/// A re-encoded image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    /// PNG or lossy WebP.
    pub format: Format,
    /// Width in pixels.
    pub width: u16,
    /// Height in pixels.
    pub height: u16,
    /// The encoded file (≤ 6 MiB, structure checked).
    pub bytes: Vec<u8>,
}

/// Why no image came back. Every variant means "draw the placeholder".
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MediaError {
    /// The input is over 10 MiB; nothing was sent.
    #[error("image of {0} bytes is over the 10 MiB limit")]
    InputTooLarge(usize),
    /// Status 1: unsupported type, too large, or still over 6 MiB after halving.
    #[error("image refused by the media worker")]
    Refused,
    /// Status 2: the image could not be decoded, or its instance trapped or ran out of time
    /// (with the worker's `BATHYS-ERROR media` line when it sent one).
    #[error("image could not be decoded{}", .0.as_deref().map(|m| format!(": {m}")).unwrap_or_default())]
    Failed(Option<String>),
    /// No result within the host-side deadline; the worker was killed.
    #[error("media worker gave no result within {0:?}; it was stopped")]
    Timeout(Duration),
    /// The worker died while handling the image.
    #[error("media worker died: {0}")]
    Crashed(String),
    /// The worker sent something that is not a valid result; it was killed.
    #[error("media worker sent a malformed result: {0}")]
    Protocol(String),
    /// The worker could not be started.
    #[error("media worker could not start: {0}")]
    Spawn(String),
    /// Too many crashes recently; requests are refused for a while.
    #[error("media worker paused after repeated crashes; retry in {0:?}")]
    Unavailable(Duration),
}

/// Counters and state for hostd's health output.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkerStatus {
    /// A worker process is running.
    pub running: bool,
    /// Its pid (bwrap's under Full isolation).
    pub pid: Option<u32>,
    /// Its isolation report.
    pub isolation: Option<IsolationReport>,
    /// media.wasm is precompiled (`None` before the first start).
    pub precompiled: Option<bool>,
    /// Workers started.
    pub starts: u64,
    /// Workers lost to deaths, timeouts or malformed results.
    pub crashes: u64,
    /// Of those, host-side timeouts.
    pub timeouts: u64,
    /// Images re-encoded.
    pub served: u64,
    /// Images refused (status 1).
    pub refused: u64,
    /// Images that failed (status 2).
    pub failed: u64,
    /// Idle stops.
    pub idle_stops: u64,
    /// Requests are refused for this long after repeated crashes.
    pub paused_for: Option<Duration>,
    /// A request was in progress: the other fields are from the end of the previous one.
    pub busy: bool,
    /// The last start, crash or precompile problem.
    pub last_problem: Option<String>,
}

type RawResult = Result<(ResultHeader, Vec<u8>), String>;

/// A running worker and its I/O threads.
struct Running {
    /// No request has been answered yet (the module may still be compiling).
    fresh: bool,
    process: SandboxProcess,
    report: IsolationReport,
    frames: Option<SyncSender<Vec<u8>>>,
    results: Receiver<RawResult>,
    errors: Receiver<String>,
}

impl Running {
    /// Close stdin (the worker exits at end of input), then make sure it is gone.
    fn stop(mut self) {
        self.frames = None;
        if !matches!(self.process.wait_timeout(Duration::from_secs(2)), Ok(Some(_))) {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
    }

    fn kill(mut self) {
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

struct State {
    running: Option<Running>,
    precompiled: Option<Option<Precompiled>>,
    last_used: Instant,
    crash_times: VecDeque<Instant>,
    paused_until: Option<Instant>,
    status: WorkerStatus,
}

struct Shared {
    config: MediaConfig,
    state: Mutex<State>,
    /// The status as of the last time `state` was released, for [`MediaWorker::status`] calls
    /// made while a request holds `state`.
    snapshot: Mutex<WorkerStatus>,
}

/// The media worker client (cheap to share: requests are serialised internally).
pub struct MediaWorker {
    shared: Arc<Shared>,
    reaper: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for MediaWorker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MediaWorker").field("config", &self.shared.config).finish_non_exhaustive()
    }
}

impl MediaWorker {
    /// Check the configuration; nothing is started until the first request.
    pub fn new(config: MediaConfig) -> Result<MediaWorker, MediaError> {
        for (what, p) in [("exec", &config.exec), ("media_wasm", &config.media_wasm), ("empty_dir", &config.empty_dir)]
        {
            if !p.is_absolute() {
                return Err(MediaError::Spawn(format!("{what} must be an absolute path: {}", p.display())));
            }
        }
        if !config.media_wasm.is_file() {
            return Err(MediaError::Spawn(format!("{} is not a file", config.media_wasm.display())));
        }
        check_empty_dir(&config.empty_dir)?;
        let shared = Arc::new(Shared {
            config,
            state: Mutex::new(State {
                running: None,
                precompiled: None,
                last_used: Instant::now(),
                crash_times: VecDeque::new(),
                paused_until: None,
                status: WorkerStatus::default(),
            }),
            snapshot: Mutex::new(WorkerStatus::default()),
        });
        let weak = Arc::downgrade(&shared);
        let reaper = thread::Builder::new()
            .name("bathys-media-idle".into())
            .spawn(move || reaper(weak))
            .map_err(|e| MediaError::Spawn(format!("idle thread: {e}")))?;
        Ok(MediaWorker { shared, reaper: Some(reaper) })
    }

    /// Re-encode one image (§5.1): `want` [`Request::Auto`] gives PNG for images with alpha and
    /// lossy WebP otherwise; [`Request::Png`] always gives PNG. Waits at most the configured
    /// `request_timeout` for the result (not counting a worker start).
    pub fn request(&self, image: &[u8], want: Request) -> Result<Encoded, MediaError> {
        self.request_with_timeout(image, want, self.shared.config.request_timeout)
    }

    /// [`MediaWorker::request`] with its own deadline.
    pub fn request_with_timeout(&self, image: &[u8], want: Request, timeout: Duration) -> Result<Encoded, MediaError> {
        let header = frame_header(want, image.len()).map_err(|_| MediaError::InputTooLarge(image.len()))?;
        let mut frame = Vec::with_capacity(header.len() + image.len());
        frame.extend_from_slice(&header);
        frame.extend_from_slice(image);
        let mut st = self.lock();
        let r = self.request_locked(&mut st, frame, want, timeout);
        self.shared.refresh(&st);
        r
    }

    fn request_locked(
        &self,
        st: &mut MutexGuard<'_, State>,
        frame: Vec<u8>,
        want: Request,
        timeout: Duration,
    ) -> Result<Encoded, MediaError> {
        if let Some(until) = st.paused_until {
            let now = Instant::now();
            if until > now {
                return Err(MediaError::Unavailable(until - now));
            }
            st.paused_until = None;
        }
        st.last_used = Instant::now();
        let mut frame = Some(frame);
        for attempt in 0..2 {
            self.ensure_running(st)?;
            let sent = {
                let run = st.running.as_mut().expect("running");
                while run.errors.try_recv().is_ok() {}
                run.frames.as_ref().expect("frames").send(frame.take().expect("frame"))
            };
            if let Err(mpsc::SendError(f)) = sent {
                // The writer is gone: the worker died before taking this frame. Start a fresh
                // one and try once more.
                frame = Some(f);
                self.lost(st, "worker exited before the request was sent".into(), false);
                if attempt == 0 {
                    continue;
                }
                return Err(MediaError::Crashed("worker exited before the request was sent".into()));
            }
            let compiling = st.precompiled.as_ref().is_some_and(Option::is_none);
            let run = st.running.as_mut().expect("running");
            let wait = if run.fresh && compiling { timeout + self.shared.config.compile_allowance } else { timeout };
            let outcome = run.results.recv_timeout(wait);
            run.fresh = false;
            let r = match outcome {
                Ok(Ok((h, body))) => match check_output(want, &h, &body) {
                    Ok(()) => self.answer(st, h, body),
                    Err(m) => {
                        self.lost(st, format!("malformed result: {m}"), false);
                        Err(MediaError::Protocol(m))
                    }
                },
                Ok(Err(m)) => {
                    let m = self.exit_detail(st, m);
                    self.lost(st, m.clone(), false);
                    Err(MediaError::Crashed(m))
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let m = self.exit_detail(st, "worker output closed".into());
                    self.lost(st, m.clone(), false);
                    Err(MediaError::Crashed(m))
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.lost(st, format!("no result within {timeout:?}"), true);
                    Err(MediaError::Timeout(timeout))
                }
            };
            st.last_used = Instant::now();
            return r;
        }
        unreachable!("the loop returns")
    }

    /// Stop the worker now (it starts again on the next request).
    pub fn stop(&self) {
        let mut st = self.lock();
        if let Some(r) = st.running.take() {
            r.stop();
        }
        self.shared.refresh(&st);
    }

    /// Counters and state for health. Never waits for a request in progress: it then returns
    /// the state as of the previous request with `busy` set.
    pub fn status(&self) -> WorkerStatus {
        let mut st = match self.shared.state.try_lock() {
            Ok(st) => st,
            Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => {
                let mut s = self.shared.snapshot.lock().unwrap_or_else(|p| p.into_inner()).clone();
                s.busy = true;
                return s;
            }
        };
        self.reap_exited(&mut st);
        self.shared.refresh(&st)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.shared.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Count a worker that exited on its own (for example the cgroup OOM killer while idle).
    fn reap_exited(&self, st: &mut State) {
        let exited = match st.running.as_mut() {
            Some(r) => !matches!(r.process.try_wait(), Ok(None)),
            None => false,
        };
        if exited {
            let detail = self.exit_detail(st, "worker exited".into());
            self.lost(st, detail, false);
        }
    }

    /// Start a worker if none is running (or the last one exited).
    fn ensure_running(&self, st: &mut State) -> Result<(), MediaError> {
        self.reap_exited(st);
        if st.running.is_some() {
            return Ok(());
        }
        if let Some(until) = st.paused_until {
            return Err(MediaError::Unavailable(until.saturating_duration_since(Instant::now())));
        }
        let cfg = &self.shared.config;
        check_empty_dir(&cfg.empty_dir)?;
        if st.precompiled.is_none() {
            let pre = match &cfg.cache_dir {
                None => None,
                Some(dir) => match bathys_sandbox::precompile(&cfg.exec, &cfg.media_wasm, dir) {
                    Ok(p) => Some(p),
                    Err(e) => {
                        // Not a safety problem: the sandbox then compiles media.wasm itself.
                        st.status.last_problem = Some(format!("precompile failed, compiling in the sandbox: {e}"));
                        None
                    }
                },
            };
            st.status.precompiled = Some(pre.is_some());
            st.precompiled = Some(pre);
        }
        let spec = SandboxSpec {
            isolation: cfg.isolation,
            precompiled: st.precompiled.clone().flatten(),
            ..SandboxSpec::media_worker(&cfg.empty_dir, &cfg.media_wasm, &cfg.exec)
        };
        let child = match bathys_sandbox::spawn_with(&spec, &cfg.spawn) {
            Ok(c) => c,
            Err(e) => {
                let m = e.to_string();
                st.status.last_problem = Some(m.clone());
                self.count_crash(st);
                return Err(MediaError::Spawn(m));
            }
        };
        let (stdin, stdout, stderr, process, report) = child.split();
        let (ftx, frx) = mpsc::sync_channel::<Vec<u8>>(1);
        let (rtx, rrx) = mpsc::sync_channel::<RawResult>(1);
        let (etx, erx) = mpsc::sync_channel::<String>(16);
        let spawned = (|| -> std::io::Result<()> {
            thread::Builder::new().name("bathys-media-in".into()).spawn(move || writer(stdin, frx))?;
            thread::Builder::new().name("bathys-media-out".into()).spawn(move || reader(stdout, rtx))?;
            let hook = cfg.on_stderr.clone();
            thread::Builder::new().name("bathys-media-err".into()).spawn(move || errors(stderr, etx, hook))?;
            Ok(())
        })();
        if let Err(e) = spawned {
            return Err(MediaError::Spawn(format!("I/O threads: {e}")));
        }
        st.status.starts += 1;
        st.status.isolation = Some(report.clone());
        st.running = Some(Running { fresh: true, process, report, frames: Some(ftx), results: rrx, errors: erx });
        Ok(())
    }

    /// Map a checked result.
    fn answer(&self, st: &mut State, h: ResultHeader, body: Vec<u8>) -> Result<Encoded, MediaError> {
        match h.status {
            Status::Ok => {
                st.status.served += 1;
                Ok(Encoded { format: h.format, width: h.width, height: h.height, bytes: body })
            }
            Status::Refused => {
                st.status.refused += 1;
                Err(MediaError::Refused)
            }
            Status::Error => {
                st.status.failed += 1;
                // bathys-sandbox writes its BATHYS-ERROR line before the result.
                let line = st.running.as_ref().and_then(|r| r.errors.recv_timeout(Duration::from_millis(50)).ok());
                Err(MediaError::Failed(line))
            }
        }
    }

    /// The worker is gone or must go: kill it and count a crash.
    fn lost(&self, st: &mut State, why: String, timeout: bool) {
        if let Some(r) = st.running.take() {
            r.kill();
        }
        if timeout {
            st.status.timeouts += 1;
        }
        st.status.last_problem = Some(why);
        self.count_crash(st);
    }

    fn count_crash(&self, st: &mut State) {
        let cfg = &self.shared.config;
        let now = Instant::now();
        st.status.crashes += 1;
        st.crash_times.push_back(now);
        while st.crash_times.front().is_some_and(|t| now.duration_since(*t) > cfg.crash_window) {
            st.crash_times.pop_front();
        }
        if st.crash_times.len() as u32 >= cfg.max_crashes {
            st.paused_until = Some(now + cfg.cooldown);
            st.crash_times.clear();
        }
    }

    /// Add the exit status (when the process has exited) to a crash message.
    fn exit_detail(&self, st: &mut State, base: String) -> String {
        let Some(r) = st.running.as_mut() else { return base };
        match r.process.wait_timeout(Duration::from_millis(200)) {
            Ok(Some(s)) => format!("{base} ({:?}, {s})", r.process.exit_kind(s)),
            _ => base,
        }
    }
}

impl Drop for MediaWorker {
    fn drop(&mut self) {
        self.stop();
        if let Some(h) = self.reaper.take() {
            h.thread().unpark();
            // The reaper exits once it cannot upgrade its Weak; `shared` is dropped after this.
            drop(h);
        }
    }
}

impl Shared {
    /// Compute the status from `st` and store it as the snapshot.
    fn refresh(&self, st: &State) -> WorkerStatus {
        let mut s = st.status.clone();
        s.running = st.running.is_some();
        s.pid = st.running.as_ref().map(|r| r.process.id());
        s.isolation = st.running.as_ref().map(|r| r.report.clone()).or(s.isolation);
        s.paused_for = st.paused_until.and_then(|u| u.checked_duration_since(Instant::now()));
        s.busy = false;
        *self.snapshot.lock().unwrap_or_else(|p| p.into_inner()) = s.clone();
        s
    }
}

/// Stops the worker after the idle timeout. Exits when the [`MediaWorker`] is dropped.
fn reaper(shared: Weak<Shared>) {
    loop {
        let Some(s) = shared.upgrade() else { return };
        let idle = s.config.idle_timeout;
        let wait = {
            let mut st = s.state.lock().unwrap_or_else(|p| p.into_inner());
            let since = st.last_used.elapsed();
            if st.running.is_some() && since >= idle {
                if let Some(r) = st.running.take() {
                    r.stop();
                }
                st.status.idle_stops += 1;
                s.refresh(&st);
                idle
            } else if st.running.is_some() {
                idle - since
            } else {
                idle
            }
        };
        drop(s);
        thread::park_timeout(wait.clamp(Duration::from_millis(20), Duration::from_secs(1)));
    }
}

fn writer(mut stdin: ChildStdin, frames: Receiver<Vec<u8>>) {
    while let Ok(f) = frames.recv() {
        if stdin.write_all(&f).and_then(|()| stdin.flush()).is_err() {
            return;
        }
    }
}

fn reader(mut stdout: ChildStdout, results: SyncSender<RawResult>) {
    loop {
        let mut h = [0u8; RESULT_HEADER_LEN];
        let mut got = 0;
        while got < h.len() {
            match stdout.read(&mut h[got..]) {
                Ok(0) => {
                    let _ = results.send(Err(if got == 0 {
                        "worker output closed".into()
                    } else {
                        "worker output ended inside a result".into()
                    }));
                    return;
                }
                Ok(n) => got += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => {
                    let _ = results.send(Err(format!("reading worker output: {e}")));
                    return;
                }
            }
        }
        let header = match ResultHeader::parse(&h) {
            Ok(x) => x,
            Err(e) => {
                let _ = results.send(Err(format!("malformed result header: {e}")));
                return;
            }
        };
        let mut body = vec![0u8; header.len];
        if let Err(e) = stdout.read_exact(&mut body) {
            let _ = results.send(Err(format!("worker output ended inside a result: {e}")));
            return;
        }
        if results.send(Ok((header, body))).is_err() {
            return;
        }
    }
}

/// Forward stderr lines; keep `BATHYS-ERROR` lines for the request that caused them.
fn errors(stderr: ChildStderr, lines: SyncSender<String>, hook: Option<StderrHook>) {
    let mut r = BufReader::new(stderr);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match r.by_ref().take(64 << 10).read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let raw = String::from_utf8_lossy(&buf);
        let line: String = raw
            .trim_end_matches(['\n', '\r'])
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(512)
            .collect();
        if let Some(h) = &hook {
            h(&line);
        }
        if let StderrLine::Error { kind, message } = parse_stderr_line(&line) {
            if kind == "media" {
                let _ = lines.try_send(message.to_owned());
            }
        }
    }
}

fn check_empty_dir(dir: &std::path::Path) -> Result<(), MediaError> {
    let mut entries =
        std::fs::read_dir(dir).map_err(|e| MediaError::Spawn(format!("empty_dir {}: {e}", dir.display())))?;
    if entries.next().is_some() {
        return Err(MediaError::Spawn(format!("empty_dir {} is not empty", dir.display())));
    }
    Ok(())
}

/// CRC-32 (ISO-HDLC, as PNG uses) of `data`.
fn crc32(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    !data.iter().fold(!0u32, |c, &b| t[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8))
}

/// Every chunk of a PNG the worker returned: exactly what the encoder writes (IHDR, one or more
/// IDAT, IEND, each with a correct CRC, nothing after IEND). A worker that a hostile image took
/// over could otherwise hand renderers any chunk (iCCP, zTXt, a vendor chunk) for their decoders
/// to parse, since the first and last chunk alone say nothing about what lies between.
fn check_png_chunks(b: &[u8]) -> Result<(), String> {
    let mut off = 8;
    let mut index = 0;
    let mut idats = 0;
    loop {
        if b.len() - off < 12 {
            return Err(format!("PNG chunk {index} is truncated"));
        }
        let len = u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]) as usize;
        if len > b.len() - off - 12 {
            return Err(format!("PNG chunk {index} claims {len} bytes past the end"));
        }
        let kind = &b[off + 4..off + 8];
        let end = off + 8 + len;
        let crc = u32::from_be_bytes([b[end], b[end + 1], b[end + 2], b[end + 3]]);
        if crc32(&b[off + 4..end]) != crc {
            return Err(format!("PNG chunk {index} ({}) has a bad CRC", String::from_utf8_lossy(kind)));
        }
        match (index, kind) {
            (0, b"IHDR") => {}
            (0, _) => return Err("PNG does not start with IHDR".into()),
            (_, b"IDAT") => idats += 1,
            (_, b"IEND") if len == 0 && idats > 0 => {
                return if end + 4 == b.len() { Ok(()) } else { Err("data after the PNG's IEND".into()) };
            }
            (_, k) => return Err(format!("unexpected PNG chunk {:?}", String::from_utf8_lossy(k))),
        }
        off = end + 4;
        index += 1;
    }
}

/// Check a result before trusting it (the worker processed hostile bytes).
pub fn check_output(want: Request, h: &ResultHeader, b: &[u8]) -> Result<(), String> {
    if h.status != Status::Ok {
        return Ok(());
    }
    if want == Request::Png && h.format != Format::Png {
        return Err(format!("asked for PNG, got {:?}", h.format));
    }
    let (w, hh) = (u32::from(h.width), u32::from(h.height));
    match h.format {
        Format::Png => {
            if b.len() < 8 + 25 + 12 || !b.starts_with(b"\x89PNG\r\n\x1a\n") || &b[12..16] != b"IHDR" {
                return Err("not a PNG with IHDR first".into());
            }
            if u32::from_be_bytes([b[8], b[9], b[10], b[11]]) != 13 {
                return Err("bad IHDR length".into());
            }
            let iw = u32::from_be_bytes([b[16], b[17], b[18], b[19]]);
            let ih = u32::from_be_bytes([b[20], b[21], b[22], b[23]]);
            if (iw, ih) != (w, hh) {
                return Err(format!("PNG is {iw}x{ih}, header says {w}x{hh}"));
            }
            if b[24] != 8 || !matches!(b[25], 0 | 2 | 4 | 6) || b[26..29] != [0, 0, 0] {
                return Err("PNG is not 8-bit non-interlaced gray/RGB(A)".into());
            }
            if b[b.len() - 12..] != [0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82] {
                return Err("PNG does not end with IEND".into());
            }
            check_png_chunks(b)?;
        }
        Format::Webp => {
            if b.len() < 30 || &b[0..4] != b"RIFF" || &b[8..16] != b"WEBPVP8 " {
                return Err("not a simple lossy WebP".into());
            }
            let riff = u32::from_le_bytes([b[4], b[5], b[6], b[7]]) as usize;
            let chunk = u32::from_le_bytes([b[16], b[17], b[18], b[19]]) as usize;
            if riff + 8 != b.len() || 20 + chunk + (chunk & 1) != b.len() {
                return Err("WebP sizes do not match the file".into());
            }
            if b[23..26] != [0x9d, 0x01, 0x2a] {
                return Err("WebP VP8 key frame start code missing".into());
            }
            let vw = u32::from(u16::from_le_bytes([b[26], b[27]]) & 0x3fff);
            let vh = u32::from(u16::from_le_bytes([b[28], b[29]]) & 0x3fff);
            if (vw, vh) != (w, hh) {
                return Err(format!("WebP is {vw}x{vh}, header says {w}x{hh}"));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::MAX_INPUT_BYTES;

    fn ok(format: Format, w: u16, h: u16, len: usize) -> ResultHeader {
        ResultHeader { status: Status::Ok, format, width: w, height: h, len }
    }

    fn chunk(v: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        v.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = v.len();
        v.extend_from_slice(kind);
        v.extend_from_slice(data);
        let crc = crc32(&v[start..]);
        v.extend_from_slice(&crc.to_be_bytes());
    }

    fn png_with(w: u32, h: u32, middle: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = w.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        chunk(&mut v, b"IHDR", &ihdr);
        for (k, d) in middle {
            chunk(&mut v, k, d);
        }
        chunk(&mut v, b"IEND", &[]);
        v
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        png_with(w, h, &[(b"IDAT", b"\x78\x9c\x03\0\0\0\0\x01")])
    }

    #[test]
    fn crc_matches_png() {
        // The IEND chunk's well-known CRC, and the standard check value.
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn png_results_hold_only_the_encoder_s_chunks() {
        let ok_h = |b: &[u8]| ok(Format::Png, 3, 2, b.len());
        let idat: (&[u8; 4], &[u8]) = (b"IDAT", b"\x78\x9c\x03\0\0\0\0\x01");
        let good = png_with(3, 2, &[idat, idat]);
        check_output(Request::Auto, &ok_h(&good), &good).unwrap();
        // A smuggled chunk anywhere between IHDR and IEND (text, ICC, vendor) is refused.
        for extra in [b"tEXt", b"zTXt", b"iCCP", b"eXIf", b"acTL", b"vpAg"] {
            let bad = png_with(3, 2, &[idat, (extra, b"payload")]);
            let e = check_output(Request::Auto, &ok_h(&bad), &bad).unwrap_err();
            assert!(e.contains("unexpected PNG chunk"), "{e}");
        }
        // No image data, a bad CRC, a lying length, data after IEND, a second IHDR.
        let none = png_with(3, 2, &[]);
        assert!(check_output(Request::Auto, &ok_h(&none), &none).is_err());
        let mut crc = good.clone();
        crc[40] ^= 1;
        assert!(check_output(Request::Auto, &ok_h(&crc), &crc).unwrap_err().contains("CRC"));
        let twice = png_with(3, 2, &[idat, (b"IHDR", b"\0\0\0\x03\0\0\0\x02\x08\x06\0\0\0")]);
        assert!(check_output(Request::Auto, &ok_h(&twice), &twice).is_err());
        let mut trailing = good.clone();
        let iend = trailing.split_off(trailing.len() - 12);
        trailing.extend_from_slice(&iend);
        trailing.splice(trailing.len() - 12..trailing.len() - 12, b"ZIP\x03\x04".iter().copied());
        assert!(check_output(Request::Auto, &ok_h(&trailing), &trailing).is_err());
        let mut long = good.clone();
        long[33..37].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(check_output(Request::Auto, &ok_h(&long), &long).is_err());
    }

    fn webp(w: u16, h: u16) -> Vec<u8> {
        let mut vp8 = vec![0x10, 0x02, 0x00, 0x9d, 0x01, 0x2a];
        vp8.extend_from_slice(&w.to_le_bytes());
        vp8.extend_from_slice(&h.to_le_bytes());
        vp8.extend_from_slice(&[0; 6]);
        let mut v = b"RIFF".to_vec();
        v.extend_from_slice(&((12 + vp8.len()) as u32).to_le_bytes());
        v.extend_from_slice(b"WEBPVP8 ");
        v.extend_from_slice(&(vp8.len() as u32).to_le_bytes());
        v.extend(vp8);
        v
    }

    #[test]
    fn output_checks() {
        let p = png(3, 2);
        check_output(Request::Auto, &ok(Format::Png, 3, 2, p.len()), &p).unwrap();
        assert!(check_output(Request::Auto, &ok(Format::Png, 3, 3, p.len()), &p).unwrap_err().contains("3x2"));
        let mut no_iend = p.clone();
        no_iend.truncate(p.len() - 1);
        assert!(check_output(Request::Auto, &ok(Format::Png, 3, 2, no_iend.len()), &no_iend).is_err());
        let w = webp(5, 4);
        check_output(Request::Auto, &ok(Format::Webp, 5, 4, w.len()), &w).unwrap();
        assert!(check_output(Request::Png, &ok(Format::Webp, 5, 4, w.len()), &w).unwrap_err().contains("PNG"));
        assert!(check_output(Request::Auto, &ok(Format::Webp, 5, 5, w.len()), &w).is_err());
        assert!(check_output(Request::Auto, &ok(Format::Webp, 5, 4, 3), b"abc").is_err());
        assert!(check_output(Request::Auto, &ok(Format::Png, 5, 4, w.len()), &w).is_err(), "WebP bytes labelled PNG");
        check_output(Request::Png, &ResultHeader::failure(Status::Refused), &[]).unwrap();
    }

    #[test]
    fn config_is_checked() {
        let d = tempfile::tempdir().unwrap();
        let wasm = d.path().join("m.wasm");
        std::fs::write(&wasm, b"\0asm").unwrap();
        let empty = d.path().join("empty");
        std::fs::create_dir(&empty).unwrap();
        let cfg = |exec: &str, empty: &std::path::Path| MediaConfig::new(exec, &wasm, empty, Isolation::NoBwrap);
        assert!(matches!(MediaWorker::new(cfg("relative/exec", &empty)), Err(MediaError::Spawn(_))));
        assert!(MediaWorker::new(cfg("/bin/true", &empty)).is_ok());
        assert!(
            matches!(MediaWorker::new(cfg("/bin/true", d.path())), Err(MediaError::Spawn(m)) if m.contains("not empty"))
        );
        let w = MediaWorker::new(cfg("/bin/true", &empty)).unwrap();
        assert_eq!(
            w.request(&vec![0; MAX_INPUT_BYTES + 1], Request::Auto),
            Err(MediaError::InputTooLarge(MAX_INPUT_BYTES + 1))
        );
        assert_eq!(w.status().starts, 0, "nothing was started for an oversized input");
    }
}
