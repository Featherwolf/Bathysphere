// SPDX-License-Identifier: GPL-2.0-or-later
//! Global keyboard shortcuts through gamescope's `gamescope_action_binding` protocol
//! (SPEC §8.4: hostd binds `XF86Launch9` with Ctrl+Shift and toggles the overlay).
//!
//! ```no_run
//! # async fn demo() -> bathys_system::Result<()> {
//! use bathys_system::gamescope::action_binding::{ActionBindingClient, BindFlags};
//! use bathys_system::gamescope::keysym::{Keysym, Modifiers};
//! use bathys_system::gamescope::session::GamescopeSession;
//! use bathys_system::gamescope::version::no_block_decision;
//!
//! let session = GamescopeSession::detect().expect("not in a gamescope session");
//! let socket = session.wayland_socket().unwrap();
//! let client = ActionBindingClient::connect(&socket, no_block_decision(None, None)).await?;
//! let mut binding = client.bind(&[Keysym::XF86_LAUNCH9], Modifiers::CTRL | Modifiers::SHIFT, BindFlags::BLOCK)?;
//! while let Some(ev) = binding.next().await {
//!     println!("overlay chord #{} at {} ns", ev.sequence, ev.time_ns);
//! }
//! // The stream ends when gamescope goes away.
//! # Ok(()) }
//! ```
//!
//! Each binding gets one trigger per left/right modifier combination (see
//! [`super::keysym`]); `arm` flags come from the [`NoBlockDecision`] (see
//! [`super::version`] for why `no_block` must be *set* to swallow a key on current
//! gamescope). Releases before 3.16.26 have trigger bugs unrelated to `no_block` (a binding
//! can stop matching until gamescope restarts); [`super::version::hotkey_issues`] and
//! [`super::GamescopeProbe::hotkey_issues`] report them so hostd can say so in health and
//! point to the fallbacks (SPEC §8.4).
//!
//! Requests are sent from the calling thread; a tokio task owns the event queue and reads
//! the socket through `AsyncFd`, so a client must be created inside a tokio runtime.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll};
use tokio::io::unix::AsyncFd;
use tokio::io::Interest;
use tokio::sync::{mpsc, Notify};
use wayland_client::backend::{ObjectId, WaylandError};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::wl_registry::WlRegistry;
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};

use super::keysym::{encode_trigger, keyboard_triggers, Keysym, Modifiers};
use super::protocol::action_binding::gamescope_action_binding::{
    self, ArmFlag, GamescopeActionBinding, TriggerFlag,
};
use super::protocol::action_binding::gamescope_action_binding_manager::{
    self, GamescopeActionBindingManager,
};
use super::version::NoBlockDecision;
use super::wayland::{blocking, open_socket, wayland_err, DEFAULT_TIMEOUT};
use crate::error::{Error, Result};

bitflags::bitflags! {
    /// How a binding behaves.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct BindFlags: u8 {
        /// Keep the key press away from the focused app (and from later bindings).
        /// Translated to `arm` flags per the gamescope version; see
        /// [`ActionBinding::blocks`] for whether it can work.
        const BLOCK = 0b01;
        /// Disarm after the first trigger ([`ActionBinding::rearm`] arms it again).
        const ONE_SHOT = 0b10;
    }
}

/// A `triggered` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerEvent {
    /// gamescope's global trigger counter.
    pub sequence: u32,
    /// Trigger time, `CLOCK_MONOTONIC` nanoseconds (`time_hi << 32 | time_lo`).
    pub time_ns: u64,
    /// Triggered by a keyboard trigger (the only kind gamescope has).
    pub keyboard: bool,
}

type Senders = Arc<Mutex<HashMap<ObjectId, mpsc::UnboundedSender<TriggerEvent>>>>;

fn lock(s: &Senders) -> MutexGuard<'_, HashMap<ObjectId, mpsc::UnboundedSender<TriggerEvent>>> {
    s.lock().unwrap_or_else(|p| p.into_inner())
}

struct PumpState {
    senders: Senders,
}

impl Dispatch<WlRegistry, GlobalListContents> for PumpState {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wayland_client::protocol::wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<GamescopeActionBindingManager, ()> for PumpState {
    fn event(
        _: &mut Self,
        _: &GamescopeActionBindingManager,
        _: gamescope_action_binding_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<GamescopeActionBinding, ()> for PumpState {
    fn event(
        state: &mut Self,
        proxy: &GamescopeActionBinding,
        event: gamescope_action_binding::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // `Triggered` is the only event of gamescope_action_binding v1.
        let gamescope_action_binding::Event::Triggered {
            sequence,
            time_lo,
            time_hi,
            trigger_flags,
        } = event;
        let keyboard = match trigger_flags {
            WEnum::Value(f) => f.contains(TriggerFlag::Keyboard),
            WEnum::Unknown(v) => v & 1 != 0,
        };
        let ev = TriggerEvent {
            sequence,
            time_ns: (u64::from(time_hi) << 32) | u64::from(time_lo),
            keyboard,
        };
        if let Some(tx) = lock(&state.senders).get(&proxy.id()) {
            let _ = tx.send(ev);
        }
    }
}

struct Inner {
    conn: Connection,
    qh: QueueHandle<PumpState>,
    manager: GamescopeActionBindingManager,
    senders: Senders,
    decision: NoBlockDecision,
    wake: Arc<Notify>,
    alive: Arc<AtomicBool>,
    guard: UnixStream,
    pump: tokio::task::JoinHandle<()>,
}

impl Inner {
    fn flush(&self) {
        match self.conn.flush() {
            Ok(()) => {}
            // The socket buffer is full; the pump retries.
            Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => self.wake.notify_one(),
            Err(_) => self.alive.store(false, Ordering::SeqCst),
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.manager.destroy();
        let _ = self.conn.flush();
        let _ = self.guard.shutdown(Shutdown::Both);
        self.pump.abort();
    }
}

/// A connection to gamescope used for action bindings. Cloning shares the connection; it
/// closes when the last clone and the last [`ActionBinding`] are dropped.
#[derive(Clone)]
pub struct ActionBindingClient {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for ActionBindingClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionBindingClient")
            .field("decision", &self.inner.decision)
            .field("alive", &self.is_connected())
            .finish()
    }
}

async fn pump(
    conn: Connection,
    mut queue: EventQueue<PumpState>,
    mut state: PumpState,
    wake: Arc<Notify>,
    alive: Arc<AtomicBool>,
) {
    // A dup of the socket owned by the AsyncFd, so the fd it watches can never be closed
    // under it.
    let afd = conn
        .backend()
        .poll_fd()
        .try_clone_to_owned()
        .ok()
        .and_then(|owned| {
            // SAFETY: `owned` is an open fd that the AsyncFd owns until it is dropped, and
            // `OwnedFd::as_raw_fd` always returns that same fd.
            unsafe { AsyncFd::register_with_interest(owned, Interest::READABLE) }.ok()
        });
    if let Some(afd) = afd {
        loop {
            if queue.dispatch_pending(&mut state).is_err() {
                break;
            }
            match conn.flush() {
                Ok(()) => {}
                Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
            let Some(read_guard) = queue.prepare_read() else {
                continue;
            };
            tokio::select! {
                r = afd.readable() => {
                    let Ok(mut ready) = r else { break };
                    match read_guard.read() {
                        // The Rust backend reports an empty socket as WouldBlock, but libwayland
                        // (the system backend, which a workspace build selects through another
                        // crate's features) reports it as a successful read of nothing. Clear
                        // the readiness only once the socket is really empty, so no data is left
                        // unread and an empty socket does not spin this loop.
                        Ok(_) if !socket_has_data(afd.get_ref()) => ready.clear_ready(),
                        Ok(_) => {}
                        Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => ready.clear_ready(),
                        Err(_) => break,
                    }
                }
                _ = wake.notified() => drop(read_guard),
            }
        }
    }
    alive.store(false, Ordering::SeqCst);
    // Dropping the senders ends every binding's stream.
    lock(&state.senders).clear();
}

/// Whether `fd` (a connected socket) has unread data or a pending end of stream; `false` only
/// when a non-blocking peek finds it empty (`EAGAIN`). Other errors count as data, so the next
/// read reports them.
fn socket_has_data(fd: &std::os::fd::OwnedFd) -> bool {
    use std::os::fd::AsRawFd;
    let mut byte = 0u8;
    // SAFETY: `fd` is an open socket for the duration of the call, and the buffer is one valid,
    // writable byte.
    let n = unsafe {
        libc::recv(
            fd.as_raw_fd(),
            (&raw mut byte).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    if n >= 0 {
        return true;
    }
    let e = std::io::Error::last_os_error().raw_os_error();
    !(e == Some(libc::EAGAIN) || e == Some(libc::EWOULDBLOCK))
}

impl ActionBindingClient {
    /// Connect to the gamescope Wayland socket at `socket` (see
    /// [`super::session::GamescopeSession::wayland_socket`]) and bind the manager.
    /// [`Error::Unsupported`] if gamescope does not advertise `gamescope_action_binding_manager`.
    pub async fn connect(socket: &Path, decision: NoBlockDecision) -> Result<Self> {
        let (stream, _) = open_socket(socket)?;
        Self::from_stream(stream, decision).await
    }

    /// Like [`ActionBindingClient::connect`] over an already connected socket (tests use a
    /// socket pair with a mock server).
    pub async fn from_stream(stream: UnixStream, decision: NoBlockDecision) -> Result<Self> {
        let guard = stream.try_clone()?;
        let conn = Connection::from_socket(stream).map_err(|e| wayland_err("connect", e))?;
        let c = conn.clone();
        let (globals, queue) =
            blocking(guard.try_clone()?, DEFAULT_TIMEOUT, "registry", move || {
                registry_queue_init::<PumpState>(&c).map_err(|e| wayland_err("registry", e))
            })
            .await?;
        let qh = queue.handle();
        let manager: GamescopeActionBindingManager = globals
            .bind(&qh, 1..=1, ())
            .map_err(|e| Error::unsupported(format!("gamescope_action_binding_manager: {e}")))?;
        let senders: Senders = Arc::default();
        let wake = Arc::new(Notify::new());
        let alive = Arc::new(AtomicBool::new(true));
        let state = PumpState {
            senders: senders.clone(),
        };
        let pump = tokio::spawn(pump(
            conn.clone(),
            queue,
            state,
            wake.clone(),
            alive.clone(),
        ));
        let inner = Inner {
            conn,
            qh,
            manager,
            senders,
            decision,
            wake,
            alive,
            guard,
            pump,
        };
        inner.flush();
        Ok(ActionBindingClient {
            inner: Arc::new(inner),
        })
    }

    /// The `no_block` decision this client uses.
    pub fn decision(&self) -> NoBlockDecision {
        self.inner.decision
    }

    /// `false` once gamescope closed the connection (all streams have ended then).
    pub fn is_connected(&self) -> bool {
        self.inner.alive.load(Ordering::SeqCst)
    }

    /// Bind `keysyms` held with `modifiers`. See [`ActionBindingClient::bind_described`].
    pub fn bind(
        &self,
        keysyms: &[Keysym],
        modifiers: Modifiers,
        flags: BindFlags,
    ) -> Result<ActionBinding> {
        self.bind_described(keysyms, modifiers, flags, "Bathysphere")
    }

    /// Bind `keysyms` held with `modifiers`; `description` shows up in gamescope's
    /// `binding` log. Returns a stream of trigger events. Fails with
    /// [`Error::InvalidArgument`] for chords gamescope can never match, and
    /// [`Error::Wayland`] if the connection is gone.
    pub fn bind_described(
        &self,
        keysyms: &[Keysym],
        modifiers: Modifiers,
        flags: BindFlags,
        description: &str,
    ) -> Result<ActionBinding> {
        if !self.is_connected() {
            return Err(Error::Wayland("gamescope connection closed".into()));
        }
        let triggers = keyboard_triggers(keysyms, modifiers)?;
        let arm_flags = self.inner.decision.semantics.arm_flags(
            flags.contains(BindFlags::BLOCK),
            flags.contains(BindFlags::ONE_SHOT),
        );
        let (tx, rx) = mpsc::unbounded_channel();
        let proxy = self.inner.manager.create_action_binding(&self.inner.qh, ());
        // Registered before anything is flushed, so no event can be missed.
        lock(&self.inner.senders).insert(proxy.id(), tx);
        proxy.set_description(description.to_string());
        for t in &triggers {
            proxy.add_keyboard_trigger(encode_trigger(t));
        }
        proxy.arm(ArmFlag::from_bits_retain(arm_flags));
        self.inner.flush();
        Ok(ActionBinding {
            proxy,
            rx,
            inner: self.inner.clone(),
            arm_flags,
            triggers,
            blocks: flags.contains(BindFlags::BLOCK) && self.inner.decision.semantics.can_block(),
        })
    }

    /// Wait until gamescope has processed everything sent so far (a `wl_display.sync`
    /// round trip handled by the event task). Useful in tests and before reporting a
    /// binding as active.
    pub async fn sync(&self) -> Result<()> {
        let (tx, mut rx) = mpsc::unbounded_channel::<()>();
        let cb = self.inner.conn.display().sync(&self.inner.qh, SyncDone(tx));
        self.inner.flush();
        let r = tokio::time::timeout(DEFAULT_TIMEOUT, rx.recv()).await;
        drop(cb);
        match r {
            Ok(Some(())) => Ok(()),
            Ok(None) => Err(Error::Wayland("gamescope connection closed".into())),
            Err(_) => Err(Error::Timeout("gamescope Wayland: sync".into())),
        }
    }
}

struct SyncDone(mpsc::UnboundedSender<()>);

impl Dispatch<wayland_client::protocol::wl_callback::WlCallback, SyncDone> for PumpState {
    fn event(
        _: &mut Self,
        _: &wayland_client::protocol::wl_callback::WlCallback,
        event: wayland_client::protocol::wl_callback::Event,
        data: &SyncDone,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wayland_client::protocol::wl_callback::Event::Done { .. } = event {
            let _ = data.0.send(());
        }
    }
}

/// One armed binding: a stream of [`TriggerEvent`]s. Dropping it destroys the binding.
pub struct ActionBinding {
    proxy: GamescopeActionBinding,
    rx: mpsc::UnboundedReceiver<TriggerEvent>,
    inner: Arc<Inner>,
    arm_flags: u32,
    triggers: Vec<Vec<Keysym>>,
    blocks: bool,
}

impl std::fmt::Debug for ActionBinding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActionBinding")
            .field("arm_flags", &self.arm_flags)
            .field("triggers", &self.triggers)
            .field("blocks", &self.blocks)
            .finish()
    }
}

impl ActionBinding {
    /// Next trigger; `None` once the connection to gamescope is gone.
    pub async fn next(&mut self) -> Option<TriggerEvent> {
        self.rx.recv().await
    }

    /// Arm again with the same flags (after a one-shot trigger, or after [`ActionBinding::disarm`]).
    pub fn rearm(&self) {
        self.proxy.arm(ArmFlag::from_bits_retain(self.arm_flags));
        self.inner.flush();
    }

    /// Stop triggering without destroying the binding.
    pub fn disarm(&self) {
        self.proxy.disarm();
        self.inner.flush();
    }

    /// The raw `arm` flags sent.
    pub fn arm_flags(&self) -> u32 {
        self.arm_flags
    }

    /// The trigger sets sent with `add_keyboard_trigger`.
    pub fn triggers(&self) -> &[Vec<Keysym>] {
        &self.triggers
    }

    /// Whether the key press is kept from the app (requested *and* possible on this gamescope).
    pub fn blocks(&self) -> bool {
        self.blocks
    }
}

impl futures_core::Stream for ActionBinding {
    type Item = TriggerEvent;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<TriggerEvent>> {
        self.rx.poll_recv(cx)
    }
}

impl Drop for ActionBinding {
    fn drop(&mut self) {
        lock(&self.inner.senders).remove(&self.proxy.id());
        self.proxy.destroy();
        self.inner.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::socket_has_data;
    use std::io::Write;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    #[test]
    fn socket_has_data_peeks_without_consuming() {
        let (mut a, b) = UnixStream::pair().unwrap();
        b.set_nonblocking(true).unwrap();
        let fd: OwnedFd = b.try_clone().unwrap().into();
        assert!(!socket_has_data(&fd), "empty socket");
        a.write_all(b"x").unwrap();
        assert!(socket_has_data(&fd));
        assert!(socket_has_data(&fd), "a peek leaves the byte in place");
        // A process another test forks in this moment holds a copy of `a` until it execs: the
        // stream ends when that copy closes too.
        let copy = a.try_clone().unwrap();
        drop(a);
        let late = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(copy);
        });
        assert!(socket_has_data(&fd), "unread data before the end of stream");
        let mut buf = [0u8; 1];
        assert_eq!(std::io::Read::read(&mut &b, &mut buf).unwrap(), 1);
        assert!(
            ended(&fd),
            "end of stream counts, so the next read reports it"
        );
        late.join().unwrap();
    }

    /// Does the socket report data within 5 s, once every copy of its peer has closed?
    fn ended(fd: &OwnedFd) -> bool {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !socket_has_data(fd) {
            if std::time::Instant::now() > until {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        true
    }
}
