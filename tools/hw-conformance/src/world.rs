// SPDX-FileCopyrightText: 2026 Featherwolf
// SPDX-License-Identifier: MIT

//! One scenario's world: a private directory (`/tmp/bathys-XXXXXXXX`, mode 0700) holding the
//! fake root, a private bus, the fake system services, the provider under supervision, a
//! `NOTIFY_SOCKET` (the suite plays systemd for the watchdog), and D-Bus clients playing
//! hostd and steamos-manager's relay.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use zbus::names::BusName;
use zbus::zvariant::{OwnedValue, Value};
use zbus::Connection;

use crate::bus::PrivateBus;
use crate::fakes::{self, Logind};
use crate::kernel::{Kernel, TreeOpts};
use crate::supervise::{self, Mode, Supervised};

/// The provider's main bus name.
pub const MAIN: &str = "io.github.featherwolf.Bathysphere.Hw1";
/// The Hw1 object.
pub const PATH: &str = "/io/github/featherwolf/Bathysphere/Hw1";
/// The remotes' object.
pub const REMOTES: &str = "/io/github/featherwolf/Bathysphere/Hw1/SteamOSManager";
/// Interface prefix.
pub const P: &str = "io.github.featherwolf.Bathysphere.Hw1.";
/// steamos-manager interface prefix.
pub const SOM: &str = "com.steampowered.SteamOSManager1.";

/// How to run the provider under test.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ProviderSpec {
    /// The binary.
    pub binary: PathBuf,
    /// Arguments; `{root}`, `{bus}` and `{scale}` are replaced.
    pub args: Vec<String>,
    /// Arguments for the `ExecStopPost` run.
    pub restore_args: Vec<String>,
    /// The supervisor mode (who emulates the kernel).
    pub mode: Mode,
    /// Timer scale passed with `--time-scale` (1.0: real time, flag not passed).
    pub scale: f64,
    /// The provider's name, for `/etc/<name>`, `/var/lib/<name>`, `/run/<name>`.
    pub name: String,
}

/// Scenario options.
#[derive(Debug, Clone, Default)]
pub struct WorldOpts {
    /// The device tree.
    pub tree: TreeOpts,
    /// power-profiles-daemon: None, Some(false) PPD, Some(true) tuned-ppd.
    pub ppd: Option<bool>,
    /// PowerStation owns its name.
    pub powerstation: bool,
    /// `/etc/<provider>/limits.toml` contents.
    pub limits_toml: Option<String>,
    /// `/etc/<provider>/disabled` exists at start.
    pub disabled: bool,
    /// The fake logind's session user (None: the suite's uid).
    pub session_uid: Option<u32>,
    /// Do not start the provider.
    pub no_start: bool,
    /// Pass `WATCHDOG_USEC=5000000`.
    pub watchdog: bool,
}

/// A D-Bus error reply: (name, message).
pub type DbusErr = (String, String);

/// A recorded `Changed` signal.
#[derive(Debug, Clone)]
pub struct ChangedSig {
    /// When.
    pub at: Instant,
    /// Knob.
    pub knob: String,
    /// Reason.
    pub reason: String,
}

/// A paced D-Bus client (at most ~15 calls per second, under the provider's 20/s limit).
#[derive(Clone)]
pub struct Client {
    /// The connection.
    pub conn: Connection,
    last: Arc<Mutex<Instant>>,
    paced: bool,
}

fn split_err(e: zbus::Error) -> DbusErr {
    match e {
        zbus::Error::MethodError(n, d, _) => (n.to_string(), d.unwrap_or_default()),
        zbus::Error::FDO(f) => {
            use zbus::DBusError;
            match *f {
                zbus::fdo::Error::ZBus(zbus::Error::MethodError(n, d, _)) => {
                    (n.to_string(), d.unwrap_or_default())
                }
                other => (
                    other.name().to_string(),
                    other.description().unwrap_or_default().to_string(),
                ),
            }
        }
        // Not an answer from the bus: the suite's own connection or encoding failed.
        other => ("client".into(), other.to_string()),
    }
}

impl Client {
    fn new(conn: Connection) -> Self {
        Client {
            conn,
            last: Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1))),
            paced: true,
        }
    }

    /// Without pacing (the rate-limit check).
    pub fn unpaced(mut self) -> Self {
        self.paced = false;
        self
    }

    async fn pace(&self) {
        if !self.paced {
            return;
        }
        let wait = {
            let mut l = self.last.lock().unwrap_or_else(|p| p.into_inner());
            let next = *l + Duration::from_millis(70);
            let now = Instant::now();
            let at = next.max(now);
            *l = at;
            at - now
        };
        tokio::time::sleep(wait).await;
    }

    /// Call `dest` `path` `iface.method(body)`.
    pub async fn call<B>(
        &self,
        dest: &str,
        path: &str,
        iface: &str,
        method: &str,
        body: &B,
    ) -> Result<zbus::Message, DbusErr>
    where
        B: serde::ser::Serialize + zbus::zvariant::DynamicType,
    {
        self.pace().await;
        let r = tokio::time::timeout(
            Duration::from_secs(15),
            self.conn
                .call_method(Some(dest), path, Some(iface), method, body),
        )
        .await;
        match r {
            Ok(Ok(m)) => Ok(m),
            Ok(Err(e)) => Err(split_err(e)),
            Err(_) => Err((
                "timeout".into(),
                format!("{iface}.{method} did not answer in 15 s"),
            )),
        }
    }

    /// A Hw1 method on the main object.
    pub async fn hw1<B>(
        &self,
        iface: &str,
        method: &str,
        body: &B,
    ) -> Result<zbus::Message, DbusErr>
    where
        B: serde::ser::Serialize + zbus::zvariant::DynamicType,
    {
        self.call(MAIN, PATH, &format!("{P}{iface}"), method, body)
            .await
    }

    /// Get a property.
    pub async fn get(
        &self,
        dest: &str,
        path: &str,
        iface: &str,
        prop: &str,
    ) -> Result<OwnedValue, DbusErr> {
        let m = self
            .call(
                dest,
                path,
                "org.freedesktop.DBus.Properties",
                "Get",
                &(iface, prop),
            )
            .await?;
        m.body()
            .deserialize::<OwnedValue>()
            .map_err(|e| ("deserialize".into(), e.to_string()))
    }

    /// A Hw1 property of the main object.
    pub async fn prop(&self, iface: &str, prop: &str) -> Result<OwnedValue, DbusErr> {
        self.get(MAIN, PATH, &format!("{P}{iface}"), prop).await
    }

    /// A property as `T`.
    pub async fn prop_as<T: TryFrom<OwnedValue>>(&self, iface: &str, prop: &str) -> Option<T> {
        T::try_from(self.prop(iface, prop).await.ok()?).ok()
    }

    /// Set a property of a remote, through the remote's own bus name (as steamos-manager's
    /// relay does).
    pub async fn set_remote(
        &self,
        iface: &str,
        prop: &str,
        value: Value<'_>,
    ) -> Result<(), DbusErr> {
        let dest = format!("{MAIN}.{iface}");
        self.call(
            &dest,
            REMOTES,
            "org.freedesktop.DBus.Properties",
            "Set",
            &(format!("{SOM}{iface}"), prop, value),
        )
        .await
        .map(|_| ())
    }

    /// Get a remote property through the remote's bus name.
    pub async fn get_remote(&self, iface: &str, prop: &str) -> Result<OwnedValue, DbusErr> {
        self.get(
            &format!("{MAIN}.{iface}"),
            REMOTES,
            &format!("{SOM}{iface}"),
            prop,
        )
        .await
    }

    /// `Describe(knob)`.
    pub async fn describe(&self, knob: &str) -> Result<HashMap<String, OwnedValue>, DbusErr> {
        let m = self.hw1("Provider1", "Describe", &(knob,)).await?;
        m.body()
            .deserialize::<HashMap<String, OwnedValue>>()
            .map_err(|e| ("deserialize".into(), e.to_string()))
    }

    /// The unique name.
    pub fn name(&self) -> String {
        self.conn
            .unique_name()
            .map(|n| n.to_string())
            .unwrap_or_default()
    }
}

/// Typed access to a `Describe` map.
pub fn d_bool(d: &HashMap<String, OwnedValue>, k: &str) -> Option<bool> {
    d.get(k).and_then(|v| bool::try_from(v).ok())
}
/// A string key of a `Describe` map.
pub fn d_str(d: &HashMap<String, OwnedValue>, k: &str) -> Option<String> {
    d.get(k)
        .and_then(|v| v.try_clone().ok())
        .and_then(|v| String::try_from(v).ok())
}
/// A `u` key of a `Describe` map.
pub fn d_u32(d: &HashMap<String, OwnedValue>, k: &str) -> Option<u32> {
    d.get(k).and_then(|v| u32::try_from(v).ok())
}

/// A scenario.
pub struct World {
    /// The scenario directory (removed on drop unless kept).
    pub dir: PathBuf,
    keep: bool,
    /// The fake root (`--sysfs-root`).
    pub root: PathBuf,
    /// The kernel model.
    pub kernel: Arc<Kernel>,
    /// The private bus.
    pub bus: PrivateBus,
    /// Fake logind.
    pub logind: Logind,
    /// hhd's unit state in the fake systemd.
    pub hhd: Arc<Mutex<bool>>,
    /// The provider spec.
    pub spec: ProviderSpec,
    /// The running provider.
    pub provider: Option<Supervised>,
    /// The suite's uid (the session user by default).
    pub uid: u32,
    /// hostd.
    pub hostd: Client,
    /// steamos-manager's user daemon (the relay).
    pub relay: Client,
    services: Vec<Connection>,
    changed: Arc<Mutex<Vec<ChangedSig>>>,
    pings: Arc<Mutex<Vec<Instant>>>,
    notify: Option<Arc<UnixDatagram>>,
    opts: WorldOpts,
}

fn mkdtemp() -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir().join("bathys-XXXXXXXX");
    let t = CString::new(base.as_os_str().as_encoded_bytes()).map_err(std::io::Error::other)?;
    let mut buf = t.into_bytes_with_nul();
    // SAFETY: a writable NUL-terminated template ending in XXXXXXXX.
    let p = unsafe { libc::mkdtemp(buf.as_mut_ptr().cast()) };
    if p.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    buf.pop();
    Ok(PathBuf::from(String::from_utf8_lossy(&buf).into_owned()))
}

impl World {
    /// Build and start a scenario.
    pub async fn new(spec: &ProviderSpec, opts: WorldOpts, keep: bool) -> Result<World, String> {
        let dir = mkdtemp().map_err(|e| format!("mkdtemp: {e}"))?;
        let root = dir.join("root");
        std::fs::create_dir_all(&root).map_err(|e| e.to_string())?;
        let kernel = Kernel::build(&root, &opts.tree, spec.mode);
        kernel.start_energy_counter();
        let name = &spec.name;
        let etc = root.join("etc").join(name);
        std::fs::create_dir_all(&etc).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(root.join("var/lib").join(name)).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(root.join("run").join(name)).map_err(|e| e.to_string())?;
        if let Some(t) = &opts.limits_toml {
            std::fs::write(etc.join("limits.toml"), t).map_err(|e| e.to_string())?;
        }
        if opts.disabled {
            std::fs::write(etc.join("disabled"), "").map_err(|e| e.to_string())?;
        }
        let bus = PrivateBus::start(&dir).map_err(|e| format!("dbus-daemon: {e}"))?;
        // SAFETY: getuid cannot fail.
        let uid = unsafe { libc::getuid() };
        let mut services = Vec::new();
        let lconn = bus.connect().await.map_err(|e| e.to_string())?;
        let logind = fakes::logind(&lconn, opts.session_uid.unwrap_or(uid))
            .await
            .map_err(|e| format!("fake logind: {e}"))?;
        services.push(lconn);
        let sconn = bus.connect().await.map_err(|e| e.to_string())?;
        let hhd = fakes::systemd(&sconn)
            .await
            .map_err(|e| format!("fake systemd: {e}"))?;
        services.push(sconn);
        if let Some(tuned) = opts.ppd {
            let c = bus.connect().await.map_err(|e| e.to_string())?;
            fakes::ppd(&c, tuned)
                .await
                .map_err(|e| format!("fake ppd: {e}"))?;
            services.push(c);
        }
        if opts.powerstation {
            let c = bus.connect().await.map_err(|e| e.to_string())?;
            c.request_name("org.shadowblip.PowerStation")
                .await
                .map_err(|e| e.to_string())?;
            services.push(c);
        }
        let hostd = Client::new(bus.connect().await.map_err(|e| e.to_string())?);
        let relay = Client::new(bus.connect().await.map_err(|e| e.to_string())?);
        let mut w = World {
            dir,
            keep,
            root,
            kernel,
            bus,
            logind,
            hhd,
            spec: spec.clone(),
            provider: None,
            uid,
            hostd,
            relay,
            services,
            changed: Arc::default(),
            pings: Arc::default(),
            notify: None,
            opts: opts.clone(),
        };
        w.listen_changed().await;
        if !opts.no_start {
            w.start().await?;
        }
        Ok(w)
    }

    /// The options this world was built with.
    pub fn opts(&self) -> &WorldOpts {
        &self.opts
    }

    /// A scaled duration (real time × the provider's time scale).
    pub fn secs(&self, s: f64) -> Duration {
        Duration::from_secs_f64(s * self.spec.scale)
    }

    /// `/etc/<provider>` in the fake root.
    pub fn etc(&self) -> PathBuf {
        self.root.join("etc").join(&self.spec.name)
    }

    /// `/var/lib/<provider>`.
    pub fn state_dir(&self) -> PathBuf {
        self.root.join("var/lib").join(&self.spec.name)
    }

    fn expand(&self, args: &[String]) -> Vec<String> {
        args.iter()
            .map(|a| {
                a.replace("{root}", &self.root.to_string_lossy())
                    .replace("{bus}", &self.bus.address)
                    .replace("{scale}", &self.spec.scale.to_string())
            })
            .collect()
    }

    fn args(&self, template: &[String]) -> Vec<String> {
        let mut out = Vec::new();
        let expanded = self.expand(template);
        let mut it = expanded.into_iter().peekable();
        while let Some(a) = it.next() {
            if a == "--time-scale" && self.spec.scale == 1.0 {
                it.next();
                continue;
            }
            out.push(a);
        }
        out
    }

    async fn listen_changed(&mut self) {
        let Ok(c) = self.bus.connect().await else {
            return;
        };
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface(format!("{P}Provider1"))
            .and_then(|b| b.member("Changed"))
            .map(|b| b.build());
        let Ok(rule) = rule else { return };
        let Ok(mut stream) = zbus::MessageStream::for_match_rule(rule, &c, Some(256)).await else {
            return;
        };
        let log = self.changed.clone();
        tokio::spawn(async move {
            while let Some(Ok(m)) = stream.next().await {
                if let Ok((knob, reason)) = m.body().deserialize::<(String, String)>() {
                    log.lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .push(ChangedSig {
                            at: Instant::now(),
                            knob,
                            reason,
                        });
                }
            }
        });
        self.services.push(c);
    }

    /// `Changed` signals so far.
    pub fn changed(&self) -> MutexGuard<'_, Vec<ChangedSig>> {
        self.changed.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Whether `Changed(knob, reason)` arrived since `since`.
    pub fn saw(&self, knob: &str, reason: &str, since: Instant) -> bool {
        self.changed()
            .iter()
            .any(|c| c.knob == knob && c.reason == reason && c.at >= since)
    }

    /// `WATCHDOG=1` datagrams so far.
    pub fn pings(&self) -> Vec<Instant> {
        self.pings.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Start (or restart) the provider and wait for its main name, up to 10 s.
    pub async fn start(&mut self) -> Result<(), String> {
        self.start_within(Duration::from_secs(10)).await
    }

    /// Start (or restart) the provider and wait for its main name, up to `within`.
    pub async fn start_within(&mut self, within: Duration) -> Result<(), String> {
        let mut cmd = Command::new(&self.spec.binary);
        cmd.args(self.args(&self.spec.args))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .env_remove("DBUS_SYSTEM_BUS_ADDRESS")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .env("RUST_BACKTRACE", "1");
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("provider.log"))
            .map_err(|e| e.to_string())?;
        cmd.stderr(log);
        if self.opts.watchdog {
            let sock_path = self.dir.join("notify.sock");
            let _ = std::fs::remove_file(&sock_path);
            let sock = Arc::new(UnixDatagram::bind(&sock_path).map_err(|e| e.to_string())?);
            sock.set_read_timeout(Some(Duration::from_millis(200))).ok();
            let pings = self.pings.clone();
            let s2 = sock.clone();
            std::thread::spawn(move || {
                let mut buf = [0u8; 4096];
                while Arc::strong_count(&s2) > 1 {
                    if let Ok(n) = s2.recv(&mut buf) {
                        let text = String::from_utf8_lossy(&buf[..n]);
                        if text.lines().any(|l| l == "WATCHDOG=1") {
                            pings
                                .lock()
                                .unwrap_or_else(|p| p.into_inner())
                                .push(Instant::now());
                        }
                    }
                }
            });
            self.notify = Some(sock);
            cmd.env("NOTIFY_SOCKET", &sock_path)
                .env("WATCHDOG_USEC", "5000000");
        }
        let sup = supervise::spawn(cmd, self.kernel.clone(), self.spec.mode)
            .map_err(|e| format!("start provider: {e}"))?;
        self.provider = Some(sup);
        self.wait_name(MAIN, true, within).await
    }

    /// Whether `name` has an owner.
    pub async fn has_owner(&self, name: &str) -> bool {
        let Ok(dbus) = zbus::fdo::DBusProxy::new(&self.hostd.conn).await else {
            return false;
        };
        let Ok(n) = BusName::try_from(name) else {
            return false;
        };
        dbus.name_has_owner(n).await.unwrap_or(false)
    }

    /// The owner's unique name.
    pub async fn owner(&self, name: &str) -> Option<String> {
        let dbus = zbus::fdo::DBusProxy::new(&self.hostd.conn).await.ok()?;
        let n = BusName::try_from(name).ok()?;
        dbus.get_name_owner(n).await.ok().map(|o| o.to_string())
    }

    /// Wait until `name` is (or is not) owned.
    pub async fn wait_name(
        &mut self,
        name: &str,
        owned: bool,
        within: Duration,
    ) -> Result<(), String> {
        let deadline = Instant::now() + within;
        loop {
            if self.has_owner(name).await == owned {
                return Ok(());
            }
            if let Some(p) = self.provider.as_mut() {
                if let Ok(Some(st)) = p.child.try_wait() {
                    if owned {
                        return Err(format!(
                            "the provider exited ({st}) before owning {name}; log:\n{}",
                            self.log_tail()
                        ));
                    }
                    return Ok(());
                }
            }
            if Instant::now() > deadline {
                return Err(format!(
                    "{name} {} within {} s; provider log:\n{}",
                    if owned { "not owned" } else { "still owned" },
                    within.as_secs(),
                    self.log_tail()
                ));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The last lines of the provider's stderr.
    pub fn log_tail(&self) -> String {
        let t = std::fs::read_to_string(self.dir.join("provider.log")).unwrap_or_default();
        let lines: Vec<&str> = t.lines().collect();
        lines[lines.len().saturating_sub(15)..].join("\n")
    }

    /// The provider's pid.
    pub fn pid(&self) -> Option<i32> {
        self.provider.as_ref().map(|p| p.pid() as i32)
    }

    /// Send a signal to the provider.
    pub fn signal(&self, sig: i32) {
        if let Some(pid) = self.pid() {
            // SAFETY: kill(2) on our own child.
            unsafe {
                libc::kill(pid, sig);
            }
        }
    }

    /// Wait for the provider to exit, up to `within`; its status.
    pub async fn wait_exit(&mut self, within: Duration) -> Option<std::process::ExitStatus> {
        let deadline = Instant::now() + within;
        loop {
            let p = self.provider.as_mut()?;
            if let Ok(Some(st)) = p.child.try_wait() {
                return Some(st);
            }
            if Instant::now() > deadline {
                return None;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Run the provider's `ExecStopPost` (`--restore-safe`) to completion under supervision.
    pub async fn restore_safe(&self) -> Result<std::process::ExitStatus, String> {
        let mut cmd = Command::new(&self.spec.binary);
        cmd.args(self.args(&self.spec.restore_args))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let mut sup = supervise::spawn(cmd, self.kernel.clone(), self.spec.mode)
            .map_err(|e| e.to_string())?;
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(Some(st)) = sup.child.try_wait() {
                return Ok(st);
            }
            if Instant::now() > deadline {
                return Err("--restore-safe did not finish in 10 s".into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// A fresh paced client connection.
    pub async fn client(&self) -> Client {
        Client::new(self.bus.connect().await.expect("connect to private bus"))
    }

    /// Poll `f` every 100 ms until it is true or `within` passes.
    pub async fn eventually<F, Fut>(&self, within: Duration, mut f: F) -> bool
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        let deadline = Instant::now() + within;
        loop {
            if f().await {
                return true;
            }
            if Instant::now() > deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Owner of the provider's root (for messages).
    pub fn root(&self) -> &Path {
        &self.root
    }
}

impl Drop for World {
    fn drop(&mut self) {
        self.provider = None;
        if !self.keep {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}
