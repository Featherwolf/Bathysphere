// SPDX-License-Identifier: GPL-2.0-or-later
//! The overlay window and its chord (§4 "Overlay", §8.3, §8.4). Owner: M4.
//!
//! - **Process**: hostd starts `bathys-overlay --mode overlay` only when asked (`overlay.*`
//!   ops, a bound chord) and only inside a gamescope session (`DISPLAY` or
//!   `GAMESCOPE_WAYLAND_DISPLAY` known from `gamescope-environment`; else `ENOTSUP`). The child
//!   gets an empty environment plus the user-session variables it needs to find hostd
//!   ([`PASSED_VARS`]) and the three gamescope variables, nothing else (§2). After first use it
//!   stays running hidden for a fast re-open; it is stopped with hostd.
//! - **Visibility**: hostd owns the shown/hidden state and pushes `overlay.visibility {shown}`
//!   to every client (the overlay maps or unmaps its window); an overlay connection that says
//!   `hello` gets the current state at once. Showing and hiding also emit the §5.2
//!   `overlay.shown`/`overlay.hidden` events and [`Event::HostUiShown`].
//! - **Chord** (§8.4): while `overlay.chord` is set and gamescope offers
//!   `gamescope_action_binding` on `$GAMESCOPE_WAYLAND_DISPLAY`, the chord is bound (blocking
//!   the key from the game where gamescope can) and each trigger toggles the overlay. The
//!   binding follows changes of the setting and of the gamescope environment.
//!
//! Device-only parts are behind [`OverlayBackend`]; [`FakeOverlay`] records spawns and lets
//! tests fire the chord.

use std::ffi::OsString;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use tokio::sync::{mpsc, watch};

use bathys_proto::api::{push_names, OverlayVisibility, Push};
use bathys_proto::paths::Paths;
use bathys_proto::rpc::HostEvent;

use crate::ctx::HostCtx;
use crate::events::{Event, HostUiSource, Received};
use crate::types::{rpc_err, ConnId, ErrorCode, RpcResult};

/// Variables of hostd's own environment the overlay process gets (everything else, and every
/// key of `gamescope-environment` except the three, stays out).
pub const PASSED_VARS: &[&str] = &[
    "HOME",
    "USER",
    "LANG",
    "LC_ALL",
    "LC_MESSAGES",
    "XDG_RUNTIME_DIR",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "BATHYS_HOME",
    "BATHYS_PREFIX",
];

/// A running overlay process.
pub trait OverlayProcess: Send + fmt::Debug {
    /// Still running?
    fn running(&mut self) -> bool;
    /// Stop it.
    fn kill(&mut self);
}

/// One bound chord: each trigger arrives on `fires`; dropping `guard` unbinds it.
pub struct ChordBinding {
    /// Triggers.
    pub fires: mpsc::Receiver<()>,
    /// Keeps the binding alive.
    pub guard: Box<dyn Send + Sync>,
}

impl fmt::Debug for ChordBinding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChordBinding").finish_non_exhaustive()
    }
}

/// The device-only side of the overlay.
#[async_trait]
pub trait OverlayBackend: Send + Sync + fmt::Debug {
    /// Start `bathys-overlay --mode overlay` with exactly `env`.
    fn spawn(&self, env: Vec<(OsString, OsString)>) -> std::io::Result<Box<dyn OverlayProcess>>;

    /// Bind `chord` (already valid per §8.4) in the gamescope session described by `env`.
    async fn bind_chord(&self, env: &[(&'static str, String)], chord: &str) -> Result<ChordBinding, String>;

    /// Does gamescope offer `gamescope_action_binding` in this session
    /// (`health.gamescope.actionBinding`)?
    async fn action_binding(&self, env: &[(&'static str, String)]) -> bool;
}

/// The real overlay: `$prefix/bin/bathys-overlay` and gamescope's action binding through
/// bathys-system.
#[derive(Debug, Clone)]
pub struct SystemOverlay {
    exec: std::path::PathBuf,
}

impl SystemOverlay {
    /// The installed overlay binary of `paths`.
    pub fn new(paths: &Paths) -> SystemOverlay {
        SystemOverlay { exec: paths.bin("bathys-overlay") }
    }
}

#[derive(Debug)]
struct ChildProcess(tokio::process::Child);

impl OverlayProcess for ChildProcess {
    fn running(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }

    fn kill(&mut self) {
        let _ = self.0.start_kill();
    }
}

fn session_of(env: &[(&'static str, String)]) -> Option<bathys_system::gamescope::session::GamescopeSession> {
    let map: std::collections::HashMap<String, String> =
        env.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect();
    bathys_system::gamescope::session::GamescopeSession::detect_with(&map)
}

#[async_trait]
impl OverlayBackend for SystemOverlay {
    fn spawn(&self, env: Vec<(OsString, OsString)>) -> std::io::Result<Box<dyn OverlayProcess>> {
        let child = tokio::process::Command::new(&self.exec)
            .args(["--mode", "overlay"])
            .env_clear()
            .envs(env)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        Ok(Box::new(ChildProcess(child)))
    }

    async fn bind_chord(&self, env: &[(&'static str, String)], chord: &str) -> Result<ChordBinding, String> {
        use bathys_system::gamescope::action_binding::{ActionBindingClient, BindFlags};
        let session = session_of(env).ok_or("no gamescope session")?;
        let socket = session.wayland_socket().ok_or("gamescope's Wayland socket is unknown")?;
        let probe =
            bathys_system::gamescope::probe(Some(session.clone()), Some(std::path::Path::new("gamescope"))).await;
        if !probe.action_binding() {
            return Err("this gamescope offers no action binding".into());
        }
        let (keys, mods) = bathys_system::gamescope::keysym::parse_chord(chord).map_err(|e| e.to_string())?;
        let client = ActionBindingClient::connect(&socket, probe.no_block).await.map_err(|e| e.to_string())?;
        let mut binding = client.bind(&keys, mods, BindFlags::BLOCK).map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::channel(8);
        let pump = tokio::spawn(async move {
            let _client = client;
            while binding.next().await.is_some() {
                if tx.send(()).await.is_err() {
                    break;
                }
            }
        });
        struct Abort(tokio::task::JoinHandle<()>);
        impl Drop for Abort {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        Ok(ChordBinding { fires: rx, guard: Box::new(Abort(pump)) })
    }

    async fn action_binding(&self, env: &[(&'static str, String)]) -> bool {
        let Some(session) = session_of(env) else { return false };
        bathys_system::gamescope::probe(Some(session), None).await.action_binding()
    }
}

/// A recording fake for tests: spawns nothing, records each spawn's environment, binds chords
/// to a channel the test fires with [`FakeOverlay::fire`].
#[derive(Debug, Clone, Default)]
pub struct FakeOverlay {
    inner: Arc<Mutex<FakeInner>>,
}

#[derive(Debug, Default)]
struct FakeInner {
    spawns: Vec<Vec<(OsString, OsString)>>,
    alive: Vec<Arc<std::sync::atomic::AtomicBool>>,
    chords: Vec<String>,
    fire: Option<mpsc::Sender<()>>,
    action_binding: bool,
}

#[derive(Debug)]
struct FakeProcess(Arc<std::sync::atomic::AtomicBool>);

impl OverlayProcess for FakeProcess {
    fn running(&mut self) -> bool {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
    fn kill(&mut self) {
        self.0.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

impl FakeOverlay {
    fn lock(&self) -> std::sync::MutexGuard<'_, FakeInner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The environment of every spawn so far.
    pub fn spawns(&self) -> Vec<Vec<(OsString, OsString)>> {
        self.lock().spawns.clone()
    }

    /// Make the running overlay process exit (a crash).
    pub fn crash(&self) {
        for a in &self.lock().alive {
            a.store(false, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Chords bound so far (rebinds included).
    pub fn chords(&self) -> Vec<String> {
        self.lock().chords.clone()
    }

    /// Fire the bound chord (`false` when none is bound).
    pub fn fire(&self) -> bool {
        self.lock().fire.as_ref().is_some_and(|t| t.try_send(()).is_ok())
    }

    /// What [`OverlayBackend::action_binding`] answers.
    pub fn set_action_binding(&self, on: bool) {
        self.lock().action_binding = on;
    }
}

#[async_trait]
impl OverlayBackend for FakeOverlay {
    fn spawn(&self, env: Vec<(OsString, OsString)>) -> std::io::Result<Box<dyn OverlayProcess>> {
        let alive = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut i = self.lock();
        i.spawns.push(env);
        i.alive.push(alive.clone());
        Ok(Box::new(FakeProcess(alive)))
    }

    async fn bind_chord(&self, env: &[(&'static str, String)], chord: &str) -> Result<ChordBinding, String> {
        if !env.iter().any(|(k, _)| *k == "GAMESCOPE_WAYLAND_DISPLAY") {
            return Err("no gamescope Wayland display".into());
        }
        let (tx, rx) = mpsc::channel(8);
        let mut i = self.lock();
        if !i.action_binding {
            return Err("no action binding".into());
        }
        i.chords.push(chord.to_owned());
        i.fire = Some(tx);
        Ok(ChordBinding { fires: rx, guard: Box::new(()) })
    }

    async fn action_binding(&self, env: &[(&'static str, String)]) -> bool {
        env.iter().any(|(k, _)| *k == "GAMESCOPE_WAYLAND_DISPLAY") && self.lock().action_binding
    }
}

/// A bound chord, with the setting and gamescope environment it was bound for.
type BoundChord = (String, Vec<(&'static str, String)>, ChordBinding);

#[derive(Debug, Default)]
struct State {
    shown: bool,
    process: Option<Box<dyn OverlayProcess>>,
}

/// hostd's overlay control.
#[derive(Debug)]
pub struct Overlay {
    ctx: HostCtx,
    backend: Arc<dyn OverlayBackend>,
    state: Mutex<State>,
    action_binding: std::sync::atomic::AtomicBool,
}

impl Overlay {
    /// The overlay over `backend`.
    pub fn new(ctx: HostCtx, backend: Arc<dyn OverlayBackend>) -> Overlay {
        Overlay { ctx, backend, state: Mutex::new(State::default()), action_binding: Default::default() }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Is the overlay shown?
    pub fn shown(&self) -> bool {
        let mut s = self.lock();
        if s.shown && !s.process.as_mut().is_some_and(|p| p.running()) {
            s.shown = false;
        }
        s.shown
    }

    /// `health.gamescope.actionBinding` (last probe).
    pub fn action_binding(&self) -> bool {
        self.action_binding.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn env(&self) -> RpcResult<Vec<(OsString, OsString)>> {
        let gs = self.ctx.gamescope_env();
        if !gs.iter().any(|(k, _)| *k == "DISPLAY" || *k == "GAMESCOPE_WAYLAND_DISPLAY") {
            return Err(rpc_err(ErrorCode::Enotsup, "the overlay needs a gamescope session (Game Mode)"));
        }
        let mut env: Vec<(OsString, OsString)> =
            PASSED_VARS.iter().filter_map(|k| std::env::var_os(k).map(|v| (OsString::from(k), v))).collect();
        env.extend(gs.into_iter().map(|(k, v)| (OsString::from(k), OsString::from(v))));
        Ok(env)
    }

    fn announce(&self, shown: bool) {
        self.ctx.clients().broadcast(&Push::new(push_names::OVERLAY_VISIBILITY, &OverlayVisibility { shown }));
        self.ctx.emit(Event::Plugin(if shown { HostEvent::OverlayShown } else { HostEvent::OverlayHidden }));
        self.ctx.set_host_ui(HostUiSource::Overlay, shown);
    }

    /// `overlay.show`.
    pub fn show(&self) -> RpcResult<()> {
        let env = self.env()?;
        {
            let mut s = self.lock();
            let alive = s.process.as_mut().is_some_and(|p| p.running());
            if !alive {
                let p = self
                    .backend
                    .spawn(env)
                    .map_err(|e| rpc_err(ErrorCode::Enotsup, format!("cannot start the overlay: {e}")))?;
                s.process = Some(p);
                tracing::info!("overlay started");
            }
            if s.shown && alive {
                return Ok(());
            }
            s.shown = true;
        }
        self.announce(true);
        Ok(())
    }

    /// `overlay.hide`.
    pub fn hide(&self) -> RpcResult<()> {
        {
            let mut s = self.lock();
            if !s.shown {
                return Ok(());
            }
            s.shown = false;
        }
        self.announce(false);
        Ok(())
    }

    /// `overlay.toggle`.
    pub fn toggle(&self) -> RpcResult<()> {
        if self.shown() {
            self.hide()
        } else {
            self.show()
        }
    }

    /// An overlay connection said `hello`: tell it whether to show.
    pub fn greet(&self, conn: ConnId) {
        let shown = self.shown();
        self.ctx.clients().send(conn, &Push::new(push_names::OVERLAY_VISIBILITY, &OverlayVisibility { shown }));
    }

    /// Stop the overlay process (hostd shutdown).
    pub fn shutdown(&self) {
        let mut s = self.lock();
        if let Some(mut p) = s.process.take() {
            p.kill();
        }
        s.shown = false;
    }

    /// Keep the chord bound to the current setting and gamescope session until `stop`.
    pub async fn run_chord(self: Arc<Self>, mut stop: watch::Receiver<bool>) {
        let mut sub = self.ctx.subscribe("api-overlay-chord");
        let mut bound: Option<BoundChord> = None;
        let mut retry = tokio::time::interval(Duration::from_secs(30));
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        'outer: loop {
            let env = self.ctx.gamescope_env();
            self.action_binding.store(self.backend.action_binding(&env).await, std::sync::atomic::Ordering::Relaxed);
            let want = self.ctx.settings().overlay.chord;
            let current = bound.as_ref().map(|(c, e, _)| (c.clone(), e.clone()));
            match (&want, current) {
                (Some(c), Some((bc, be))) if *c == bc && be == env => {}
                (Some(c), _) => {
                    bound = None;
                    match self.backend.bind_chord(&env, c).await {
                        Ok(b) => {
                            tracing::info!("overlay chord bound");
                            bound = Some((c.clone(), env.clone(), b));
                        }
                        Err(e) => tracing::info!(reason = %e, "overlay chord not bound"),
                    }
                }
                (None, _) => bound = None,
            }
            loop {
                let fired = async {
                    match bound.as_mut() {
                        Some((_, _, b)) => b.fires.recv().await,
                        None => std::future::pending().await,
                    }
                };
                tokio::select! {
                    f = fired => match f {
                        Some(()) => {
                            if let Err(e) = self.toggle() {
                                tracing::info!(error = %e, "overlay chord fired but the overlay cannot open");
                            }
                        }
                        // gamescope went away: bind again.
                        None => {
                            bound = None;
                            continue 'outer;
                        }
                    },
                    e = sub.recv() => match e {
                        Some(Received::Event(Event::SettingChanged { key })) if key == "overlay.chord" => continue 'outer,
                        // The gamescope environment changes are reported as health changes.
                        Some(Received::Event(Event::HealthChanged)) | Some(Received::Lagged { .. }) => {
                            if self.ctx.gamescope_env() != env {
                                continue 'outer;
                            }
                        }
                        Some(_) => {}
                        None => return,
                    },
                    _ = retry.tick() => {
                        if bound.is_none() && self.ctx.settings().overlay.chord.is_some() {
                            continue 'outer;
                        }
                    }
                    _ = stop.changed() => return,
                }
            }
        }
    }
}
