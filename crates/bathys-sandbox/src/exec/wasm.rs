// SPDX-License-Identifier: GPL-2.0-or-later
//! wasmtime host for runtime.wasm (SPEC §5.1).
//!
//! - WASI preview1 (`wasmtime_wasi::p1`, synchronous): stdin/stdout/stderr are the inherited
//!   pipes, `/plugin` is preopened read-only, no environment, argv `bathys-runtime --plugin-dir
//!   /plugin`, no sockets, wall and monotonic clocks only.
//! - Linear memory is capped by `StoreLimits` (`memory.grow` fails beyond the cap; the runtime's
//!   allocator turns that into its out-of-memory exit).
//! - Runaway watchdog: a thread bumps the engine epoch every 10 ms while the module is running;
//!   at each epoch deadline wasmtime asks [`Activity`] how long wasm has been running since it was
//!   last handed the end of a host line (a `\n`) or end of input. The limit counts the CPU time
//!   of the thread that runs wasm (its `pthread_getcpuclockid` clock): past
//!   [`crate::RUNAWAY_LIMIT`] (2 s of CPU time) the store traps, so a sandbox held back by its
//!   cgroup's `CPUQuota=50%` or by a busy machine is not stopped for time it was not running.
//!   A wall-clock backstop, [`crate::RUNAWAY_WALL_LIMIT`] (10 s, not counting time blocked on
//!   stdin, in polls, or writing stdout/stderr), traps a module that keeps the period open without
//!   using CPU. Only a complete line starts a new period: a module that polled stdin, or read it
//!   a byte at a time, could otherwise restart its budget as often as it liked. While the module
//!   waits on stdin the watchdog sleeps on a condition variable, so an idle sandbox causes no
//!   wakeups.
//! - The module's exit code and stderr are its own claims: codes the exec reports itself (64 and
//!   up, which includes 70–73 and, under bwrap, 128 + signal) become [`EXIT_INTERNAL`] with a
//!   `BATHYS-ERROR exit` line, and a module's stderr line that starts like one of the exec's
//!   (`BATHYS-…` other than the runtime's `BATHYS-CRASH `) is prefixed with `guest: `, so neither
//!   can impersonate a trap, an isolation failure or a seccomp kill.

use std::io::Read;
use std::os::fd::{BorrowedFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use sha2::{Digest, Sha256};
use wasmtime::{Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, Trap, UpdateDeadline};
use wasmtime_wasi::cli::{IsTerminal, StdinStream, StdoutStream};
use wasmtime_wasi::p1::WasiP1Ctx;
use wasmtime_wasi::p2::{InputStream, OutputStream, Pollable, StreamError, StreamResult};
use wasmtime_wasi::{FsPerms, I32Exit, WasiCtxBuilder};

use crate::report::{TrapKind, CRASH_PREFIX, EXIT_INTERNAL, EXIT_LOAD, EXIT_TRAP};
use crate::{EPOCH_TICK, RUNAWAY_LIMIT, RUNAWAY_WALL_LIMIT};

/// wasm call stack limit. Generous, so that in runtime.wasm the 512 KiB shadow stack in linear
/// memory (an out-of-bounds trap) is normally the limit QuickJS recursion hits first.
pub const MAX_WASM_STACK: usize = 4 << 20;
/// Native stack of the thread that runs wasm (wasm stack plus room for host calls).
pub const WASM_THREAD_STACK: usize = 8 << 20;
/// Largest single read handed to the guest.
const READ_CHUNK: usize = 64 * 1024;

/// The engine configuration. Precompiled modules are only compatible with an engine built from
/// the same configuration, so `--precompile` and the sandbox both use this.
pub fn engine_config() -> Config {
    let mut c = Config::new();
    c.epoch_interruption(true);
    c.max_wasm_stack(MAX_WASM_STACK);
    c.async_stack_size(MAX_WASM_STACK + (1 << 20));
    c.cranelift_opt_level(wasmtime::OptLevel::Speed);
    c
}

/// A short identifier of the engine build and configuration (part of `.cwasm` cache names).
pub fn engine_fingerprint(engine: &Engine) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    engine.precompile_compatibility_hash().hash(&mut h);
    env!("CARGO_PKG_VERSION").hash(&mut h);
    format!("{:016x}", h.finish())
}

/// The CPU time a thread has used, read through its CPU-time clock (`pthread_getcpuclockid`).
#[derive(Debug, Clone, Copy)]
pub struct ThreadCpuClock(libc::clockid_t);

impl ThreadCpuClock {
    /// The clock of the calling thread.
    pub fn current() -> Option<ThreadCpuClock> {
        let mut id: libc::clockid_t = 0;
        // SAFETY: pthread_self() is the calling, live thread; `id` is a valid out pointer. Neither
        // glibc nor musl makes a syscall here (the clock id encodes the thread id).
        let r = unsafe { libc::pthread_getcpuclockid(libc::pthread_self(), &mut id) };
        (r == 0).then_some(ThreadCpuClock(id))
    }

    /// CPU time used so far (user and system), or `None` if the clock cannot be read. The vDSO
    /// does not serve thread CPU clocks, so this is the `clock_gettime` syscall, which the
    /// seccomp allowlist permits with any clock id.
    pub fn now(self) -> Option<Duration> {
        let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        // SAFETY: `ts` is a valid out pointer; an invalid clock id only makes the call fail.
        let r = unsafe { libc::clock_gettime(self.0, &mut ts) };
        (r == 0 && ts.tv_sec >= 0).then(|| Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32))
    }
}

/// How long the current busy period has run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy {
    /// CPU time of the wasm thread. When its clock cannot be read, the wall time below.
    pub cpu: Duration,
    /// Wall time, not counting time blocked in stdout/stderr writes or in polls of stdin.
    pub wall: Duration,
}

impl Busy {
    /// The watchdog's verdict: `Some` once the period is past either limit.
    pub fn runaway(self) -> Option<Runaway> {
        (self.cpu >= RUNAWAY_LIMIT || self.wall >= RUNAWAY_WALL_LIMIT).then_some(Runaway(self))
    }
}

/// Busy-time accounting shared by the guest's stdio and the watchdog.
///
/// Create it on the thread that runs wasm ([`Activity::new`] measures the calling thread's CPU
/// time); the other methods may be called from any thread.
pub struct Activity {
    base: Instant,
    /// Start of the current busy period (ns since `base`), pushed forward by time spent blocked
    /// in stdout/stderr writes.
    start_ns: AtomicU64,
    /// The wasm thread's CPU-time clock (`None`: unreadable, the CPU limit then counts wall time).
    cpu: Option<ThreadCpuClock>,
    /// The wasm thread's CPU time at the start of the current busy period (ns).
    cpu_start_ns: AtomicU64,
    idle: Mutex<bool>,
    wake: Condvar,
    done: AtomicBool,
}

impl Activity {
    /// Busy from now, measuring the CPU time of the calling thread (the wasm thread).
    pub fn new() -> Arc<Activity> {
        Self::with_cpu_clock(ThreadCpuClock::current())
    }

    /// Busy from now, measuring CPU time with `cpu` (`None`: count wall time instead).
    pub fn with_cpu_clock(cpu: Option<ThreadCpuClock>) -> Arc<Activity> {
        let cpu = cpu.filter(|c| c.now().is_some());
        let act = Activity {
            base: Instant::now(),
            start_ns: AtomicU64::new(0),
            cpu,
            cpu_start_ns: AtomicU64::new(0),
            idle: Mutex::new(false),
            wake: Condvar::new(),
            done: AtomicBool::new(false),
        };
        act.cpu_start_ns.store(act.cpu_now_ns().unwrap_or(0), Ordering::SeqCst);
        Arc::new(act)
    }

    fn now_ns(&self) -> u64 {
        self.base.elapsed().as_nanos() as u64
    }

    fn cpu_now_ns(&self) -> Option<u64> {
        self.cpu.and_then(ThreadCpuClock::now).map(|d| d.as_nanos() as u64)
    }

    /// The guest is about to block reading stdin.
    pub fn enter_wait(&self) {
        *self.idle.lock().expect("activity") = true;
    }

    /// The guest got the end of a host line (or end of input): a new busy period starts.
    pub fn leave_wait(&self) {
        self.start_ns.store(self.now_ns(), Ordering::SeqCst);
        if let Some(cpu) = self.cpu_now_ns() {
            self.cpu_start_ns.store(cpu, Ordering::SeqCst);
        }
        *self.idle.lock().expect("activity") = false;
        self.wake.notify_all();
    }

    /// The guest stopped waiting on stdin without getting a complete line (a poll returned, or a
    /// read returned part of a line): the busy period goes on, without the `blocked` time.
    pub fn resume(&self, blocked: Duration) {
        self.credit(blocked);
        *self.idle.lock().expect("activity") = false;
        self.wake.notify_all();
    }

    /// `d` was spent blocked in a host write: do not count it as wasm time.
    pub fn credit(&self, d: Duration) {
        self.start_ns.fetch_add(d.as_nanos() as u64, Ordering::SeqCst);
    }

    /// Time in the current busy period.
    pub fn busy(&self) -> Busy {
        let wall = Duration::from_nanos(self.now_ns().saturating_sub(self.start_ns.load(Ordering::SeqCst)));
        let cpu = match self.cpu_now_ns() {
            Some(now) => Duration::from_nanos(now.saturating_sub(self.cpu_start_ns.load(Ordering::SeqCst))),
            None => wall,
        };
        Busy { cpu, wall }
    }

    /// Stop the watchdog.
    pub fn finish(&self) {
        self.done.store(true, Ordering::SeqCst);
        self.wake.notify_all();
    }

    /// Watchdog loop: bump `engine`'s epoch every [`EPOCH_TICK`] while the guest is busy.
    pub fn watchdog(self: &Arc<Self>, engine: Engine) -> std::thread::JoinHandle<()> {
        let me = Arc::clone(self);
        std::thread::Builder::new()
            .name("bathys-watchdog".into())
            .stack_size(64 * 1024)
            .spawn(move || loop {
                {
                    let mut idle = me.idle.lock().expect("activity");
                    while *idle && !me.done.load(Ordering::SeqCst) {
                        idle = me.wake.wait(idle).expect("activity");
                    }
                }
                if me.done.load(Ordering::SeqCst) {
                    return;
                }
                std::thread::sleep(EPOCH_TICK);
                engine.increment_epoch();
            })
            .expect("spawn watchdog")
    }
}

/// The error the epoch callback raises.
#[derive(Debug)]
pub struct Runaway(pub Busy);

impl std::fmt::Display for Runaway {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Busy { cpu, wall } = self.0;
        if cpu >= RUNAWAY_LIMIT {
            write!(
                f,
                "wasm used {} ms of CPU time without blocking on stdin (limit {} ms; {} ms wall)",
                cpu.as_millis(),
                RUNAWAY_LIMIT.as_millis(),
                wall.as_millis()
            )
        } else {
            write!(
                f,
                "wasm ran {} ms without blocking on stdin (wall-clock limit {} ms; {} ms of CPU time)",
                wall.as_millis(),
                RUNAWAY_WALL_LIMIT.as_millis(),
                cpu.as_millis()
            )
        }
    }
}

impl std::error::Error for Runaway {}

// ---------------------------------------------------------------------------------------------
// stdio
// ---------------------------------------------------------------------------------------------

fn fd0() -> BorrowedFd<'static> {
    // SAFETY: fd 0 stays open for the life of the process.
    unsafe { BorrowedFd::borrow_raw(0) }
}

/// The guest's stdin: the inherited fd 0, read directly (no helper thread).
pub struct HostStdin {
    activity: Arc<Activity>,
}

impl HostStdin {
    /// Over fd 0.
    pub fn new(activity: Arc<Activity>) -> Self {
        HostStdin { activity }
    }
}

impl IsTerminal for HostStdin {
    fn is_terminal(&self) -> bool {
        // SAFETY: isatty on fd 0.
        unsafe { libc::isatty(0) == 1 }
    }
}

impl StdinStream for HostStdin {
    fn p2_stream(&self) -> Box<dyn InputStream> {
        Box::new(StdinReader { activity: Arc::clone(&self.activity) })
    }
    fn async_stream(&self) -> Box<dyn tokio::io::AsyncRead + Send + Sync> {
        // Only WASIp3 uses this; the sandbox links preview1 alone.
        Box::new(tokio::io::empty())
    }
}

struct StdinReader {
    activity: Arc<Activity>,
}

impl StdinReader {
    /// Read up to `size` bytes; `blocked` is how long the caller already waited for them.
    fn read_now(&self, size: usize, blocked: Duration) -> StreamResult<Bytes> {
        let mut buf = vec![0u8; size.clamp(1, READ_CHUNK)];
        let t = Instant::now();
        let r = crate::sys::read_once(0, &mut buf);
        let blocked = blocked + t.elapsed();
        match r {
            Ok(0) => {
                self.activity.leave_wait();
                Err(StreamError::Closed)
            }
            Ok(n) => {
                buf.truncate(n);
                if buf.contains(&b'\n') {
                    self.activity.leave_wait();
                } else {
                    self.activity.resume(blocked);
                }
                Ok(Bytes::from(buf))
            }
            Err(e) => {
                self.activity.leave_wait();
                Err(StreamError::LastOperationFailed(e.into()))
            }
        }
    }
}

#[async_trait::async_trait]
impl Pollable for StdinReader {
    async fn ready(&mut self) {
        let t = Instant::now();
        self.activity.enter_wait();
        let _ = crate::sys::poll_readable(fd0(), None);
        // Readiness is not data: the time waited is not counted, but the period goes on.
        self.activity.resume(t.elapsed());
    }
}

#[async_trait::async_trait]
impl InputStream for StdinReader {
    fn read(&mut self, size: usize) -> StreamResult<Bytes> {
        if size == 0 {
            return Ok(Bytes::new());
        }
        match crate::sys::poll_readable(fd0(), Some(Duration::ZERO)) {
            Ok(true) => self.read_now(size, Duration::ZERO),
            Ok(false) => Ok(Bytes::new()),
            Err(e) => Err(StreamError::LastOperationFailed(e.into())),
        }
    }

    async fn blocking_read(&mut self, size: usize) -> StreamResult<Bytes> {
        if size == 0 {
            return Ok(Bytes::new());
        }
        self.activity.enter_wait();
        self.read_now(size, Duration::ZERO)
    }
}

/// The guest's stdout or stderr: the inherited fd, written directly. Time blocked in a write
/// (the host not reading) is credited to the watchdog. On stderr, lines that would read as the
/// exec's own are neutralized by a [`GuestLines`] filter.
pub struct HostOut {
    fd: RawFd,
    activity: Arc<Activity>,
    filter: Option<Arc<Mutex<GuestLines>>>,
}

impl HostOut {
    /// Over `fd` (1 or 2), unfiltered.
    pub fn new(fd: RawFd, activity: Arc<Activity>) -> Self {
        HostOut { fd, activity, filter: None }
    }

    /// Over `fd`, through `filter` (the guest's stderr).
    pub fn filtered(fd: RawFd, activity: Arc<Activity>, filter: Arc<Mutex<GuestLines>>) -> Self {
        HostOut { fd, activity, filter: Some(filter) }
    }
}

/// Prefix put before a guest stderr line that starts like one of the exec's own lines.
pub const GUEST_LINE_PREFIX: &[u8] = b"guest: ";

/// Streaming filter for the guest's stderr. The exec's lines (`BATHYS-ISOLATION…`,
/// `BATHYS-TRAP `, `BATHYS-ERROR `) are authoritative for hostd; the guest may write
/// `BATHYS-CRASH ` lines (the runtime's crash report) and free text. Any other guest line that
/// starts with `BATHYS-` is written with [`GUEST_LINE_PREFIX`] in front. Bytes at the start of a
/// line are held until they decide (at most 13), everything else passes through unchanged.
#[derive(Debug)]
pub struct GuestLines {
    at_line_start: bool,
    pending: Vec<u8>,
}

impl Default for GuestLines {
    fn default() -> Self {
        GuestLines { at_line_start: true, pending: Vec::with_capacity(16) }
    }
}

impl GuestLines {
    /// Feed `bytes`; returns what to write now.
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
        const RESERVED: &[u8] = b"BATHYS-";
        let allowed = CRASH_PREFIX.as_bytes();
        let mut out = Vec::with_capacity(bytes.len() + GUEST_LINE_PREFIX.len());
        for &b in bytes {
            if !self.at_line_start {
                out.push(b);
                self.at_line_start = b == b'\n';
                continue;
            }
            self.pending.push(b);
            let p = self.pending.as_slice();
            if b == b'\n' {
                if p.len() > RESERVED.len() && p.starts_with(RESERVED) && !p.starts_with(allowed) {
                    out.extend_from_slice(GUEST_LINE_PREFIX);
                }
                out.extend_from_slice(p);
                self.pending.clear();
                continue;
            }
            if p == allowed {
                out.extend_from_slice(p);
            } else if allowed.starts_with(p) {
                continue;
            } else {
                if p.starts_with(RESERVED) {
                    out.extend_from_slice(GUEST_LINE_PREFIX);
                }
                out.extend_from_slice(p);
            }
            self.pending.clear();
            self.at_line_start = false;
        }
        out
    }

    /// What is still held (a line start the guest never finished), with the prefix if it needs one.
    pub fn finish(&mut self) -> Vec<u8> {
        let p = std::mem::take(&mut self.pending);
        if p.is_empty() {
            return p;
        }
        let mut out = Vec::new();
        if p.starts_with(b"BATHYS-") && p.as_slice() != CRASH_PREFIX.as_bytes() {
            out.extend_from_slice(GUEST_LINE_PREFIX);
        }
        out.extend_from_slice(&p);
        out
    }
}

impl IsTerminal for HostOut {
    fn is_terminal(&self) -> bool {
        // SAFETY: isatty on an fd number.
        unsafe { libc::isatty(self.fd) == 1 }
    }
}

impl StdoutStream for HostOut {
    fn p2_stream(&self) -> Box<dyn OutputStream> {
        Box::new(OutWriter { fd: self.fd, activity: Arc::clone(&self.activity), filter: self.filter.clone() })
    }
    fn async_stream(&self) -> Box<dyn tokio::io::AsyncWrite + Send + Sync> {
        Box::new(tokio::io::empty())
    }
}

struct OutWriter {
    fd: RawFd,
    activity: Arc<Activity>,
    filter: Option<Arc<Mutex<GuestLines>>>,
}

#[async_trait::async_trait]
impl Pollable for OutWriter {
    async fn ready(&mut self) {}
}

impl OutputStream for OutWriter {
    fn write(&mut self, bytes: Bytes) -> StreamResult<()> {
        let filtered;
        let data: &[u8] = match &self.filter {
            Some(f) => {
                filtered = f.lock().expect("stderr filter").feed(&bytes);
                &filtered
            }
            None => &bytes,
        };
        let t = Instant::now();
        let r = crate::sys::write_all(self.fd, data);
        self.activity.credit(t.elapsed());
        match r {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => Err(StreamError::Closed),
            Err(e) => Err(StreamError::LastOperationFailed(e.into())),
        }
    }
    fn flush(&mut self) -> StreamResult<()> {
        Ok(())
    }
    fn check_write(&mut self) -> StreamResult<usize> {
        Ok(READ_CHUNK)
    }
}

// ---------------------------------------------------------------------------------------------
// Loading
// ---------------------------------------------------------------------------------------------

/// Why a module could not be loaded.
#[derive(Debug)]
pub struct LoadError(pub String);

/// Open a `.cwasm` hostd wrote: a regular file (no symlink) owned by us and not writable by
/// group or others, whose SHA-256 is `expected`; then map it.
pub fn load_cwasm(engine: &Engine, path: &Path, expected: &[u8; 32]) -> Result<Module, LoadError> {
    let err = |m: String| LoadError(format!("{}: {m}", path.display()));
    let mut f = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
        .map_err(|e| err(e.to_string()))?;
    let meta = f.metadata().map_err(|e| err(e.to_string()))?;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    if !meta.is_file() {
        return Err(err("not a regular file".into()));
    }
    if meta.uid() != uid {
        return Err(err(format!("owned by uid {}, not {uid}", meta.uid())));
    }
    if meta.mode() & 0o022 != 0 {
        return Err(err(format!("writable by group or others (mode {:o})", meta.mode() & 0o7777)));
    }
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| err(e.to_string()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    let got: [u8; 32] = h.finalize().into();
    if &got != expected {
        return Err(err(format!("sha256 mismatch: expected {}, got {}", hex::encode(expected), hex::encode(got))));
    }
    // SAFETY: the file is the precompiled artifact hostd wrote for this engine configuration and
    // its contents match the hash hostd computed; wasmtime additionally checks its header.
    unsafe { Module::deserialize_open_file(engine, f) }.map_err(|e| err(format!("{e:#}")))
}

/// Compile a `.wasm` file in the sandbox (no cache).
pub fn load_wasm(engine: &Engine, path: &Path) -> Result<Module, LoadError> {
    let bytes = std::fs::read(path).map_err(|e| LoadError(format!("{}: {e}", path.display())))?;
    Module::new(engine, &bytes).map_err(|e| LoadError(format!("{}: {e:#}", path.display())))
}

// ---------------------------------------------------------------------------------------------
// Running
// ---------------------------------------------------------------------------------------------

/// Store data.
pub struct HostState {
    /// WASI preview1 context.
    pub wasi: Option<WasiP1Ctx>,
    /// Memory limits.
    pub limits: StoreLimits,
}

/// A store with the sandbox limits and the runaway watchdog wired up.
pub fn new_store(
    engine: &Engine,
    memory_mb: u32,
    wasi: Option<WasiP1Ctx>,
    activity: &Arc<Activity>,
) -> Store<HostState> {
    let limits = StoreLimitsBuilder::new()
        .memory_size((memory_mb as usize) << 20)
        .memories(1)
        .tables(8)
        .table_elements(1 << 20)
        .instances(1)
        .trap_on_grow_failure(false)
        .build();
    let mut store = Store::new(engine, HostState { wasi, limits });
    store.limiter(|s| &mut s.limits);
    let act = Arc::clone(activity);
    store.set_epoch_deadline(1);
    store.epoch_deadline_callback(move |_| match act.busy().runaway() {
        Some(r) => Err(wasmtime::Error::new(r)),
        None => Ok(UpdateDeadline::Continue(1)),
    });
    store
}

/// Map a failed call to the trap kind and message.
pub fn classify(e: &wasmtime::Error) -> (TrapKind, String) {
    if let Some(r) = e.downcast_ref::<Runaway>() {
        return (TrapKind::Runaway, r.to_string());
    }
    if let Some(t) = e.downcast_ref::<Trap>() {
        let kind = match *t {
            Trap::StackOverflow => TrapKind::StackOverflow,
            Trap::MemoryOutOfBounds | Trap::HeapMisaligned => TrapKind::OutOfBounds,
            Trap::UnreachableCodeReached => TrapKind::Unreachable,
            Trap::IntegerOverflow | Trap::IntegerDivisionByZero | Trap::BadConversionToInteger => TrapKind::Arithmetic,
            Trap::TableOutOfBounds | Trap::IndirectCallToNull | Trap::BadSignature => TrapKind::BadCall,
            _ => TrapKind::Other,
        };
        return (kind, t.to_string());
    }
    (TrapKind::Host, format!("{e:#}"))
}

/// One line, no control characters, at most 1 KiB.
pub fn one_line(s: &str) -> String {
    let mut out: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if out.len() > 1024 {
        let mut cut = 1024;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
    out
}

/// Report a trap on stderr and return the exit code.
pub fn report_trap(kind: TrapKind, message: &str) -> i32 {
    let line = format!("{}{kind} {}\n", crate::report::TRAP_PREFIX, one_line(message));
    let _ = crate::sys::write_all(2, line.as_bytes());
    EXIT_TRAP
}

/// Report a sandbox-side error on stderr and return `code`.
pub fn report_error(kind: &str, message: &str, code: i32) -> i32 {
    let line = format!("{}{kind} {}\n", crate::report::ERROR_PREFIX, one_line(message));
    let _ = crate::sys::write_all(2, line.as_bytes());
    code
}

/// Run `f` on a thread with a stack big enough for [`MAX_WASM_STACK`].
pub fn on_wasm_thread<F: FnOnce() -> i32 + Send + 'static>(f: F) -> i32 {
    match std::thread::Builder::new().name("bathys-wasm".into()).stack_size(WASM_THREAD_STACK).spawn(f) {
        Ok(h) => match h.join() {
            Ok(code) => code,
            Err(_) => report_error("internal", "the wasm thread panicked", EXIT_INTERNAL),
        },
        Err(e) => report_error("internal", &format!("cannot start the wasm thread: {e}"), EXIT_INTERNAL),
    }
}

/// Load and run the module of a plugin launch. Returns the process exit code.
pub fn run_runtime(cfg: &super::args::RunConfig) -> i32 {
    let engine = match Engine::new(&engine_config()) {
        Ok(e) => e,
        Err(e) => return report_error("internal", &format!("engine: {e:#}"), EXIT_INTERNAL),
    };
    let module = match &cfg.cwasm {
        Some((p, h)) => load_cwasm(&engine, p, h),
        None => load_wasm(&engine, &cfg.wasm),
    };
    let module = match module {
        Ok(m) => m,
        Err(LoadError(m)) => return report_error("load", &m, EXIT_LOAD),
    };
    let plugin_dir = cfg.plugin_dir.clone();
    let memory_mb = cfg.memory_mb;
    on_wasm_thread(move || run_command(engine, module, &plugin_dir, memory_mb))
}

fn run_command(engine: Engine, module: Module, plugin_dir: &Path, memory_mb: u32) -> i32 {
    let rt = match tokio::runtime::Builder::new_current_thread().build() {
        Ok(rt) => rt,
        Err(e) => return report_error("internal", &format!("tokio: {e}"), EXIT_INTERNAL),
    };
    let _guard = rt.enter();
    let activity = Activity::new();
    let stderr_filter = Arc::new(Mutex::new(GuestLines::default()));
    let mut b = WasiCtxBuilder::new();
    b.allow_blocking_current_thread(true)
        .stdin(HostStdin::new(Arc::clone(&activity)))
        .stdout(HostOut::new(1, Arc::clone(&activity)))
        .stderr(HostOut::filtered(2, Arc::clone(&activity), Arc::clone(&stderr_filter)))
        .args(&["bathys-runtime", "--plugin-dir", crate::launch::PLUGIN_MOUNT])
        .allow_tcp(false)
        .allow_udp(false)
        .allow_ip_name_lookup(false);
    if let Err(e) = b.preopened_dir(plugin_dir, crate::launch::PLUGIN_MOUNT, FsPerms::ReadOnly) {
        return report_error("load", &format!("{}: {e:#}", plugin_dir.display()), EXIT_LOAD);
    }
    let wasi = b.build_p1();
    let mut store = new_store(&engine, memory_mb, Some(wasi), &activity);
    let mut linker: Linker<HostState> = Linker::new(&engine);
    if let Err(e) =
        wasmtime_wasi::p1::add_to_linker_sync(&mut linker, |s: &mut HostState| s.wasi.as_mut().expect("wasi context"))
    {
        return report_error("internal", &format!("linker: {e:#}"), EXIT_INTERNAL);
    }
    let watchdog = activity.watchdog(engine.clone());
    let code = instantiate_and_start(&linker, &mut store, &module);
    activity.finish();
    let _ = watchdog.join();
    let rest = stderr_filter.lock().expect("stderr filter").finish();
    if !rest.is_empty() {
        let _ = crate::sys::write_all(2, &rest);
        let _ = crate::sys::write_all(2, b"\n");
    }
    code
}

/// Highest exit code a module may pass through as its own. The exec's codes start at 64
/// ([`crate::report::EXIT_USAGE`], 70–73), and under bwrap 129–192 mean "killed by signal".
pub const MAX_GUEST_EXIT: i32 = 63;

/// The process exit for a module's `proc_exit(code)`: its own code when it is 0–63, else
/// [`EXIT_INTERNAL`] with a `BATHYS-ERROR exit` line, so a module cannot claim a trap (70), an
/// isolation or load failure (71, 72), or, through bwrap's 128 + n, a seccomp kill (159).
pub fn guest_exit(code: i32) -> i32 {
    if (0..=MAX_GUEST_EXIT).contains(&code) {
        code
    } else {
        report_error("exit", &format!("the module exited with {code}, outside 0..={MAX_GUEST_EXIT}"), EXIT_INTERNAL)
    }
}

fn is_trap(e: &wasmtime::Error) -> bool {
    e.downcast_ref::<Trap>().is_some() || e.downcast_ref::<Runaway>().is_some()
}

fn instantiate_and_start(linker: &Linker<HostState>, store: &mut Store<HostState>, module: &Module) -> i32 {
    let instance = match linker.instantiate(&mut *store, module) {
        Ok(i) => i,
        Err(e) if is_trap(&e) => {
            let (kind, msg) = classify(&e);
            return report_trap(kind, &msg);
        }
        // Missing imports, an initial memory above the cap, …
        Err(e) => return report_error("load", &format!("instantiate: {e:#}"), EXIT_LOAD),
    };
    let start = match instance.get_typed_func::<(), ()>(&mut *store, "_start") {
        Ok(f) => f,
        Err(e) => return report_error("load", &format!("_start: {e:#}"), EXIT_LOAD),
    };
    match start.call(&mut *store, ()) {
        Ok(()) => 0,
        Err(e) => {
            if let Some(exit) = e.downcast_ref::<I32Exit>() {
                return guest_exit(exit.0);
            }
            let (kind, msg) = classify(&e);
            report_trap(kind, &msg)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Spin until the calling thread has used `d` more CPU time.
    fn burn(d: Duration) {
        let clock = ThreadCpuClock::current().expect("thread CPU clock");
        let end = clock.now().unwrap() + d;
        while clock.now().unwrap() < end {
            std::hint::spin_loop();
        }
    }

    #[test]
    fn the_limits_are_cpu_time_with_a_wall_backstop() {
        let busy = |cpu_ms: u64, wall_ms: u64| Busy {
            cpu: Duration::from_millis(cpu_ms),
            wall: Duration::from_millis(wall_ms),
        };
        assert!(busy(1999, 9999).runaway().is_none(), "a throttled thread under both limits runs on");
        let cpu = busy(2000, 2500).runaway().expect("2 s of CPU time");
        assert!(cpu.to_string().starts_with("wasm used 2000 ms of CPU time without blocking on stdin"), "{cpu}");
        let wall = busy(150, 10_000).runaway().expect("10 s of wall time");
        assert!(
            wall.to_string().starts_with("wasm ran 10000 ms without blocking on stdin (wall-clock limit"),
            "{wall}"
        );
        assert!(wall.to_string().contains("150 ms of CPU time"), "{wall}");
    }

    #[test]
    fn a_descheduled_thread_uses_no_cpu_time() {
        let act = Activity::new();
        // Off the CPU (blocked, as a throttled or preempted thread is): wall time passes, CPU time
        // does not.
        std::thread::sleep(Duration::from_millis(300));
        let b = act.busy();
        assert!(b.wall >= Duration::from_millis(300), "{b:?}");
        assert!(b.cpu < Duration::from_millis(100), "{b:?}");
        assert!(b.runaway().is_none());
        // On the CPU: counted.
        burn(Duration::from_millis(150));
        let b = act.busy();
        assert!(b.cpu >= Duration::from_millis(150) && b.cpu <= b.wall, "{b:?}");
        // A new period starts from zero on both clocks.
        act.leave_wait();
        let b = act.busy();
        assert!(b.cpu < Duration::from_millis(50) && b.wall < Duration::from_millis(50), "{b:?}");
        // Time blocked in a write is credited to the wall clock (it uses no CPU time anyway).
        std::thread::sleep(Duration::from_millis(100));
        act.credit(Duration::from_millis(100));
        assert!(act.busy().wall < Duration::from_millis(80), "{:?}", act.busy());
    }

    #[test]
    fn the_cpu_clock_is_the_creating_threads() {
        // Created on this thread, read from another one that burns CPU: only this thread's time.
        let act = Activity::new();
        let a = Arc::clone(&act);
        let other = std::thread::spawn(move || {
            burn(Duration::from_millis(200));
            a.busy()
        })
        .join()
        .unwrap();
        assert!(other.cpu < Duration::from_millis(100), "{other:?}");
        burn(Duration::from_millis(100));
        assert!(act.busy().cpu >= Duration::from_millis(100));
    }

    #[test]
    fn without_a_cpu_clock_wall_time_counts() {
        let act = Activity::with_cpu_clock(None);
        std::thread::sleep(Duration::from_millis(50));
        let b = act.busy();
        assert_eq!(b.cpu, b.wall);
        assert!(b.cpu >= Duration::from_millis(50));
        // A clock that cannot be read (an id no thread has) is treated the same way.
        let act = Activity::with_cpu_clock(Some(ThreadCpuClock(i32::MAX as libc::clockid_t)));
        assert!(act.cpu.is_none());
    }
}
