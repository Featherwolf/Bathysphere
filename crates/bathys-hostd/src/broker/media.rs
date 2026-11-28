// SPDX-License-Identifier: GPL-2.0-or-later
//! The [`Media`] service (§5.1 media worker, §6.4). Owner: M2.
//!
//! - **The worker**: one `bathys_media::client::MediaWorker` (bathys-sandbox `--media` running
//!   media.wasm, a fresh instance per image, started on demand and stopped after 60 s idle).
//!   Every request goes through one long-lived thread, because the sandbox's
//!   `--die-with-parent` follows the thread that spawned it (a blocking-pool thread that exits
//!   would kill the worker). Isolation is chosen like the plugin launcher's (Full, then
//!   NoBwrap, else refused: fail closed, `ENOTSUP`).
//! - **References** ([`Media::plugin_image`]): `asset:<path>` (a png, jpg, jpeg or webp package
//!   path, read beneath the package without following symlinks, ≤ 10 MiB); `data-sha256:<hex>`
//!   (only while the data URL is in a delivered tree of the plugin,
//!   [`crate::supervisor::Supervisor::delivered_data_url`]; its SHA-256 is checked again); a
//!   remote `https://` URL without a port, only while it is in a delivered tree
//!   ([`crate::supervisor::Supervisor::delivered_media`]) and its host is on the plugin's
//!   `media.images` list (directly or through a group); a hostname that is also a `when`
//!   network entry only while that toggle is on (`image_host_allowed`, §3.2).
//! - **Remote fetching** uses the `net.fetch` egress ([`super::net::Egress`]: one DNS answer,
//!   every address public, the vetted address connected, TLS for the declared name): ≤ 10 MiB
//!   decoded, up to 3 redirects whose targets are again `https://` URLs on `media.images`
//!   hosts, 15 s per image; at most 4 fetches at a time and 20 per second per plugin. A queued
//!   request whose URL is no longer delivered when its turn comes is dropped (`EPERM`).
//! - **The cache**: re-encoded images in `cache/media/<id>/` (0700, files 0600, written
//!   atomically), keyed by the SHA-256 of the reference (remote URLs, data URLs) or of the
//!   plugin version and path (assets), at most 100 MiB per plugin, least recently used evicted
//!   first. M4 deletes the directory on uninstall.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex, Weak};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use base64::Engine as _;
use rustix::fs::{Mode, OFlags};
use sha2::{Digest, Sha256};
use tokio::sync::{oneshot, Semaphore};
use tokio::time::Instant;

use bathys_media::client::{Encoded, MediaConfig, MediaError, MediaWorker};
use bathys_media::frame::{Format, Request};
use bathys_proto::api::{MediaHealth, MediaState};
use bathys_proto::manifest::MediaGroups;
use bathys_proto::paths::Paths;

use super::confine::{self, kind, map_io, Kind, Op};
use super::net::{request_target, user_agent, EgressRequest};
use super::{blocking, EncodedImage, ImageWant, Media, Shared};
use crate::types::{internal, rpc_err, ErrorCode, PluginCtx, PluginId, RpcError, RpcResult};
use crate::util;

/// Largest input image (§5.1, §6.4).
pub const MAX_IMAGE_BYTES: usize = 10 * 1024 * 1024;
/// Re-encoded images kept per plugin.
pub const CACHE_QUOTA_BYTES: u64 = 100 * 1024 * 1024;
/// Remote image fetches at a time per plugin (§6.4).
pub const FETCHES_AT_A_TIME: usize = 4;
/// Remote image fetches per second per plugin (§6.4).
pub const FETCHES_PER_SECOND: usize = 20;
/// Redirects followed for a remote image (§6.4).
pub const MAX_REDIRECTS: usize = 3;
/// Time for one remote image, redirects included (§6.4).
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

const CACHE_MAGIC: &[u8; 4] = b"BMC1";
const CACHE_HEADER: usize = 9;

/// Where the media worker's files are.
#[derive(Debug, Clone)]
pub struct MediaSettings {
    /// Off: every image is `ENOTSUP` (tests that do not need images).
    pub enabled: bool,
    /// The `bathys-sandbox` binary.
    pub exec: PathBuf,
    /// media.wasm.
    pub media_wasm: PathBuf,
    /// bwrap (`None`: no Full isolation; NoBwrap needs Landlock).
    pub bwrap: Option<PathBuf>,
    /// Run the worker in a `systemd-run --user --scope` (production) or not (tests).
    pub cgroup_scope: bool,
}

impl MediaSettings {
    /// The installed sandbox and media.wasm.
    pub fn production(paths: &Paths) -> MediaSettings {
        MediaSettings {
            enabled: true,
            exec: paths.bin("bathys-sandbox"),
            media_wasm: paths.media_wasm(),
            bwrap: bathys_sandbox::probe::find_in_path("bwrap"),
            cgroup_scope: true,
        }
    }

    /// No media worker.
    pub fn disabled() -> MediaSettings {
        MediaSettings {
            enabled: false,
            exec: PathBuf::new(),
            media_wasm: PathBuf::new(),
            bwrap: None,
            cgroup_scope: false,
        }
    }
}

struct Job {
    bytes: Vec<u8>,
    want: Request,
    reply: oneshot::Sender<Result<Encoded, MediaError>>,
}

/// Per-plugin fetch admission: 4 at a time, 20 per second.
#[derive(Default)]
struct Admission {
    slots: HashMap<PluginId, Arc<Semaphore>>,
    starts: HashMap<PluginId, VecDeque<Instant>>,
}

/// The media service.
pub struct HostMedia {
    shared: Weak<Shared>,
    settings: MediaSettings,
    paths: Paths,
    uid: u32,
    groups: MediaGroups,
    jobs: Mutex<Option<mpsc::Sender<Job>>>,
    admission: Mutex<Admission>,
    health: Arc<Mutex<HealthCell>>,
}

/// What `health.media` is built from (§8.2): the worker thread's outcome and hostd's counters
/// since it started.
#[derive(Default)]
struct HealthCell {
    /// The worker, once the thread has made it (status is read from other threads).
    worker: Option<Arc<MediaWorker>>,
    /// Why the worker cannot run (the thread refused every request).
    refused: Option<String>,
    images: u64,
    errors: u64,
    timeouts: u64,
    /// The state last reported, so a change sends `health.changed`.
    last: Option<MediaState>,
}

impl HealthCell {
    fn snapshot(&self, enabled: bool) -> MediaHealth {
        let (state, reason) = if !enabled {
            (MediaState::Unavailable, Some("no media worker is configured".to_owned()))
        } else if let Some(why) = &self.refused {
            (MediaState::Unavailable, Some(why.clone()))
        } else {
            match self.worker.as_ref().map(|w| w.status()) {
                Some(st) if st.paused_for.is_some() => {
                    (MediaState::Unavailable, Some("paused after repeated crashes".to_owned()))
                }
                Some(st) if st.running => (MediaState::Running, None),
                _ => (MediaState::Idle, None),
            }
        };
        MediaHealth { state, reason, images: self.images, errors: self.errors, timeouts: self.timeouts }
    }
}

impl fmt::Debug for HostMedia {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostMedia").field("settings", &self.settings).finish_non_exhaustive()
    }
}

fn media_err(e: MediaError) -> RpcError {
    match e {
        MediaError::InputTooLarge(_) => rpc_err(ErrorCode::Equota, "the image is over 10 MiB"),
        MediaError::Refused => rpc_err(ErrorCode::Einval, "the image was refused (type, size or encoding)"),
        MediaError::Failed(_) | MediaError::Timeout(_) | MediaError::Crashed(_) | MediaError::Protocol(_) => {
            rpc_err(ErrorCode::Einval, "the image could not be decoded")
        }
        MediaError::Spawn(_) | MediaError::Unavailable(_) => {
            rpc_err(ErrorCode::Enotsup, "the media worker is not available")
        }
    }
}

fn encoded(e: Encoded) -> EncodedImage {
    EncodedImage {
        mime: if e.format == Format::Png { "image/png" } else { "image/webp" },
        bytes: e.bytes.into(),
        width: e.width,
        height: e.height,
    }
}

/// The worker thread: decides isolation once, then serves every request in order.
fn worker_thread(
    settings: MediaSettings,
    cache_root: PathBuf,
    uid: u32,
    rx: mpsc::Receiver<Job>,
    health: Arc<Mutex<HealthCell>>,
) {
    let refuse = |rx: mpsc::Receiver<Job>, why: String| {
        tracing::error!(why = %why, "the media worker cannot run; images draw placeholders");
        health.lock().unwrap_or_else(|p| p.into_inner()).refused = Some(why.clone());
        while let Ok(job) = rx.recv() {
            let _ = job.reply.send(Err(MediaError::Spawn(why.clone())));
        }
    };
    let host = bathys_sandbox::probe::probe();
    let bwrap = match &settings.bwrap {
        Some(b) => bathys_sandbox::probe::check_bwrap(b, &settings.exec),
        None => Err("bwrap not found".to_owned()),
    };
    let isolation = match host.choose(&bwrap) {
        Ok(i) => i,
        Err(e) => return refuse(rx, e),
    };
    let empty = cache_root.join("media-empty");
    let modules = cache_root.join("modules");
    for d in [&empty, &modules] {
        if let Err(e) = util::fs::ensure_private_dir(d, uid) {
            return refuse(rx, format!("{}: {e}", d.display()));
        }
    }
    let mut cfg = MediaConfig::new(&settings.exec, &settings.media_wasm, &empty, isolation);
    cfg.cache_dir = Some(modules);
    cfg.spawn.probe = Some(host);
    cfg.spawn.bwrap.clone_from(&settings.bwrap);
    if !settings.cgroup_scope {
        cfg.spawn.scope = Arc::new(bathys_sandbox::NoScope);
    }
    cfg.on_stderr = Some(Arc::new(|line: &str| tracing::debug!(line, "media worker")));
    let worker = match MediaWorker::new(cfg) {
        Ok(w) => Arc::new(w),
        Err(e) => return refuse(rx, e.to_string()),
    };
    health.lock().unwrap_or_else(|p| p.into_inner()).worker = Some(worker.clone());
    while let Ok(job) = rx.recv() {
        let _ = job.reply.send(worker.request(&job.bytes, job.want));
    }
    worker.stop();
}

/// What a reference names.
enum Source {
    Asset(String),
    Data(String),
    Remote(String),
}

impl HostMedia {
    pub(crate) fn new(shared: Weak<Shared>, settings: MediaSettings, paths: Paths, uid: u32) -> HostMedia {
        // The members consent showed, the CSP allows and delivered trees are checked against
        // (§3.2: they ship in `media-groups.json`).
        let groups = crate::consent::load_media_groups(&paths);
        HostMedia {
            shared,
            settings,
            paths,
            uid,
            groups,
            jobs: Mutex::new(None),
            admission: Mutex::new(Admission::default()),
            health: Arc::new(Mutex::new(HealthCell::default())),
        }
    }

    /// Count one re-encoding outcome and send `health.changed` when the worker's state changed.
    fn note(&self, r: &Result<Encoded, MediaError>) {
        let health = {
            let mut h = self.health.lock().unwrap_or_else(|p| p.into_inner());
            match r {
                Ok(_) => h.images += 1,
                Err(MediaError::Timeout(_)) => h.timeouts += 1,
                Err(_) => h.errors += 1,
            }
            let now = h.snapshot(self.settings.enabled);
            (h.last.replace(now.state) != Some(now.state)).then_some(())
        };
        if health.is_some() {
            if let Ok(sh) = self.shared() {
                sh.ctx.emit(crate::events::Event::HealthChanged);
            }
        }
    }

    fn shared(&self) -> RpcResult<Arc<Shared>> {
        self.shared.upgrade().ok_or_else(|| internal("the broker is gone"))
    }

    /// Re-encode on the worker thread.
    async fn encode(&self, bytes: Vec<u8>, want: ImageWant) -> RpcResult<EncodedImage> {
        if !self.settings.enabled {
            return Err(rpc_err(ErrorCode::Enotsup, "the media worker is not available"));
        }
        if bytes.len() > MAX_IMAGE_BYTES {
            self.note(&Err(MediaError::InputTooLarge(bytes.len())));
            return Err(rpc_err(ErrorCode::Equota, "the image is over 10 MiB"));
        }
        let (reply, rx) = oneshot::channel();
        let want = if want == ImageWant::Png { Request::Png } else { Request::Auto };
        {
            let mut jobs = self.jobs.lock().unwrap_or_else(|p| p.into_inner());
            if jobs.is_none() {
                let (tx, jrx) = mpsc::channel();
                let (settings, root, uid) = (self.settings.clone(), self.paths.cache_dir.clone(), self.uid);
                let health = self.health.clone();
                std::thread::Builder::new()
                    .name("bathys-media-client".into())
                    .spawn(move || worker_thread(settings, root, uid, jrx, health))
                    .map_err(|e| internal(format!("cannot start the media thread: {e}")))?;
                *jobs = Some(tx);
            }
            let sent = jobs.as_ref().is_some_and(|tx| tx.send(Job { bytes, want, reply }).is_ok());
            if !sent {
                *jobs = None;
                return Err(rpc_err(ErrorCode::Enotsup, "the media worker is not available"));
            }
        }
        let r = rx.await.map_err(|_| rpc_err(ErrorCode::Enotsup, "the media worker is not available"))?;
        self.note(&r);
        r.map(encoded).map_err(media_err)
    }

    fn classify(reference: &str) -> RpcResult<Source> {
        if let Some(p) = reference.strip_prefix("asset:") {
            let image = bathys_proto::rules::is_package_path(p)
                && p.rsplit_once('.').is_some_and(|(_, e)| ["png", "jpg", "jpeg", "webp"].contains(&e));
            if !image {
                return Err(rpc_err(ErrorCode::Eperm, "not a raster image path of the package"));
            }
            return Ok(Source::Asset(p.to_owned()));
        }
        if let Some(h) = reference.strip_prefix("data-sha256:") {
            if !bathys_proto::rules::is_lower_hex(h, 64) {
                return Err(rpc_err(ErrorCode::Eperm, "not a data-sha256 reference"));
            }
            return Ok(Source::Data(h.to_owned()));
        }
        if reference.starts_with("https://") {
            return Ok(Source::Remote(reference.to_owned()));
        }
        Err(rpc_err(ErrorCode::Eperm, "not an image reference"))
    }

    /// The bytes of a delivered data URL (`data:image/png|jpeg|webp;base64,...`).
    fn data_bytes(&self, plugin: &PluginCtx, hex: &str) -> RpcResult<Vec<u8>> {
        let sh = self.shared()?;
        let url = sh
            .ctx
            .svc()
            .supervisor
            .delivered_data_url(&plugin.id, hex)
            .ok_or_else(|| rpc_err(ErrorCode::Eperm, "the image is not in a delivered tree"))?;
        if hex::encode(Sha256::digest(url.as_bytes())) != hex {
            return Err(rpc_err(ErrorCode::Eperm, "the image is not in a delivered tree"));
        }
        let b64 = ["data:image/png;base64,", "data:image/jpeg;base64,", "data:image/webp;base64,"]
            .iter()
            .find_map(|p| url.strip_prefix(p))
            .ok_or_else(|| rpc_err(ErrorCode::Einval, "not an image data URL"))?;
        base64::engine::general_purpose::STANDARD
            .decode(b64)
            .map_err(|_| rpc_err(ErrorCode::Einval, "the data URL is not valid base64"))
    }

    /// Read a package image beneath the package directory.
    async fn asset_bytes(plugin: &PluginCtx, path: String) -> RpcResult<Vec<u8>> {
        let dir = plugin.package_dir.clone();
        blocking(move || {
            let root = confine::open_dir(&dir)
                .map_err(|_| rpc_err(ErrorCode::Enoent, "the plugin's package cannot be read"))?;
            let fd = confine::open_beneath(root.as_fd(), &path, OFlags::RDONLY | OFlags::NONBLOCK, Mode::empty())
                .map_err(|e| map_io(e, Op::Read))?;
            let st = rustix::fs::fstat(&fd).map_err(|e| map_io(e.into(), Op::Read))?;
            let size = match kind(&st) {
                Kind::File(n) => n,
                _ => return Err(rpc_err(ErrorCode::Einval, "the path is not a regular file")),
            };
            if size > MAX_IMAGE_BYTES as u64 {
                return Err(rpc_err(ErrorCode::Equota, "the image is over 10 MiB"));
            }
            let mut buf = Vec::with_capacity(size as usize);
            std::fs::File::from(fd)
                .take(MAX_IMAGE_BYTES as u64 + 1)
                .read_to_end(&mut buf)
                .map_err(|e| map_io(e, Op::Read))?;
            if buf.len() > MAX_IMAGE_BYTES {
                return Err(rpc_err(ErrorCode::Equota, "the image is over 10 MiB"));
            }
            Ok(buf)
        })
        .await
    }

    /// Is `url` an allowed remote image of `plugin` right now: `https://` without a port, its
    /// host on `media.images` (directly or through a group) and, for a hostname that is also a
    /// `when` network entry, only while that toggle is on (§3.2, §6.4; a toggle with no stored
    /// value has its default). Checked for every redirect hop and before a cache hit.
    fn check_remote(&self, plugin: &PluginCtx, url: &str) -> RpcResult<String> {
        let u = bathys_proto::rules::parse_web_url(url, bathys_proto::rules::MAX_WEB_URL_BYTES)
            .map_err(|_| rpc_err(ErrorCode::Eperm, "not an allowed image URL"))?;
        let m = &plugin.manifest;
        if u.port.is_some() || !m.media.allows_image_host(&u.host, &self.groups) {
            return Err(rpc_err(ErrorCode::Eperm, "the image host is not on the plugin's media.images list"));
        }
        let settings = self.shared()?.ctx.plugin_settings(m);
        if !bathys_proto::manifest::image_host_allowed(m, &self.groups, &settings, &u.host) {
            return Err(rpc_err(ErrorCode::Eperm, "the image host is turned off by the plugin's settings"));
        }
        Ok(u.host)
    }

    fn delivered(&self, plugin: &PluginCtx, reference: &str) -> RpcResult<()> {
        let sh = self.shared()?;
        if sh.ctx.svc().supervisor.delivered_media(&plugin.id, reference) {
            Ok(())
        } else {
            Err(rpc_err(ErrorCode::Eperm, "the image is not in a delivered tree"))
        }
    }

    /// Wait for a fetch slot (4 at a time, 20 per second); the returned permit holds the slot.
    async fn admit(&self, plugin: &PluginId) -> RpcResult<tokio::sync::OwnedSemaphorePermit> {
        let sem = {
            let mut a = self.admission.lock().unwrap_or_else(|p| p.into_inner());
            a.slots.entry(plugin.clone()).or_insert_with(|| Arc::new(Semaphore::new(FETCHES_AT_A_TIME))).clone()
        };
        let permit = sem.acquire_owned().await.map_err(|_| internal("the fetch queue closed"))?;
        loop {
            let wait = {
                let mut a = self.admission.lock().unwrap_or_else(|p| p.into_inner());
                let now = Instant::now();
                let starts = a.starts.entry(plugin.clone()).or_default();
                while starts.front().is_some_and(|t| now.saturating_duration_since(*t) >= Duration::from_secs(1)) {
                    starts.pop_front();
                }
                if starts.len() < FETCHES_PER_SECOND {
                    starts.push_back(now);
                    None
                } else {
                    starts.front().map(|t| Duration::from_secs(1).saturating_sub(now.saturating_duration_since(*t)))
                }
            };
            match wait {
                None => return Ok(permit),
                Some(d) => tokio::time::sleep(d).await,
            }
        }
    }

    /// Fetch a remote image with the egress rules, following up to 3 redirects to allowed
    /// image hosts.
    async fn fetch_remote(&self, plugin: &PluginCtx, url: &str) -> RpcResult<Vec<u8>> {
        let sh = self.shared()?;
        let deadline = Instant::now() + FETCH_TIMEOUT;
        let ua = user_agent(plugin.id.as_str());
        let mut current = url.to_owned();
        for hop in 0..=MAX_REDIRECTS {
            let host = self.check_remote(plugin, &current)?;
            let target = request_target(&current)?;
            let req = EgressRequest {
                host: &host,
                target: &target,
                method: "GET",
                headers: &[],
                body: &[],
                user_agent: &ua,
                deadline,
                max_body: MAX_IMAGE_BYTES as u64,
            };
            let mut buf = Vec::new();
            let resp = sh
                .egress
                .fetch(&req, &mut |c: &[u8]| {
                    buf.extend_from_slice(c);
                    Ok(())
                })
                .await?;
            match resp.status {
                200 => return Ok(buf),
                301 | 302 | 303 | 307 | 308 if hop < MAX_REDIRECTS => {
                    let loc = resp
                        .headers
                        .iter()
                        .find(|(n, _)| n == "location")
                        .map(|(_, v)| v.clone())
                        .ok_or_else(|| rpc_err(ErrorCode::Enet, "a redirect without a location"))?;
                    let next = url::Url::parse(&current)
                        .and_then(|base| base.join(&loc))
                        .map_err(|_| rpc_err(ErrorCode::Enet, "an invalid redirect location"))?;
                    current = next.as_str().to_owned();
                }
                301 | 302 | 303 | 307 | 308 => return Err(rpc_err(ErrorCode::Enet, "too many redirects")),
                404 | 410 => return Err(rpc_err(ErrorCode::Enoent, "the image server has no such image")),
                _ => return Err(rpc_err(ErrorCode::Enet, "the image server did not return the image")),
            }
        }
        Err(rpc_err(ErrorCode::Enet, "too many redirects"))
    }

    fn cache_key(plugin: &PluginCtx, source: &Source, want: ImageWant) -> String {
        let mut h = Sha256::new();
        h.update(if want == ImageWant::Png { &b"png\0"[..] } else { &b"auto\0"[..] });
        match source {
            Source::Asset(p) => {
                h.update(b"asset\0");
                h.update(plugin.version().to_string().as_bytes());
                h.update(b"\0");
                h.update(p.as_bytes());
            }
            Source::Data(hex) => {
                h.update(b"data\0");
                h.update(hex.as_bytes());
            }
            Source::Remote(u) => {
                h.update(b"remote\0");
                h.update(u.as_bytes());
            }
        }
        hex::encode(h.finalize())
    }
}

/// The plugin's media cache directory (created 0700).
fn cache_dir(paths: &Paths, uid: u32, id: &PluginId) -> RpcResult<PathBuf> {
    let dir = paths.media_cache_dir(id);
    if let Some(parent) = dir.parent() {
        util::fs::ensure_private_dir(parent, uid).map_err(|_| internal("the media cache cannot be used"))?;
    }
    util::fs::ensure_private_dir(&dir, uid).map_err(|_| internal("the media cache cannot be used"))?;
    Ok(dir)
}

fn cache_get(dir: &Path, key: &str) -> Option<EncodedImage> {
    let path = dir.join(format!("{key}.img"));
    let bytes = super::storage::read_private(&path, 7 * 1024 * 1024).ok()??;
    if bytes.len() < CACHE_HEADER || &bytes[..4] != CACHE_MAGIC {
        return None;
    }
    let mime = match bytes[4] {
        0 => "image/png",
        1 => "image/webp",
        _ => return None,
    };
    let width = u16::from_le_bytes([bytes[5], bytes[6]]);
    let height = u16::from_le_bytes([bytes[7], bytes[8]]);
    // Least recently used: a hit refreshes the file time.
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(&path) {
        let _ = f.set_modified(SystemTime::now());
    }
    Some(EncodedImage { mime, bytes: bytes[CACHE_HEADER..].to_vec().into(), width, height })
}

fn cache_put(dir: &Path, key: &str, img: &EncodedImage) {
    let mut out = Vec::with_capacity(CACHE_HEADER + img.bytes.len());
    out.extend_from_slice(CACHE_MAGIC);
    out.push(if img.mime == "image/png" { 0 } else { 1 });
    out.extend_from_slice(&img.width.to_le_bytes());
    out.extend_from_slice(&img.height.to_le_bytes());
    out.extend_from_slice(&img.bytes);
    if util::fs::write_atomic(&dir.join(format!("{key}.img")), &out, 0o600).is_err() {
        return;
    }
    evict(dir, CACHE_QUOTA_BYTES);
}

/// Delete the least recently used entries until the directory holds at most `quota` bytes.
pub(crate) fn evict(dir: &Path, quota: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<(SystemTime, u64, PathBuf)> = rd
        .filter_map(Result::ok)
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = entries.iter().map(|(_, n, _)| n).sum();
    if total <= quota {
        return;
    }
    entries.sort_by_key(|(t, _, _)| *t);
    for (_, n, p) in entries {
        if total <= quota {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total = total.saturating_sub(n);
        }
    }
}

#[async_trait]
impl Media for HostMedia {
    async fn plugin_image(&self, plugin: &PluginCtx, reference: &str) -> RpcResult<EncodedImage> {
        let source = HostMedia::classify(reference)?;
        let want = ImageWant::Auto;
        match &source {
            Source::Asset(_) => {}
            Source::Data(hex) => {
                self.data_bytes(plugin, hex)?;
            }
            Source::Remote(url) => {
                self.check_remote(plugin, url)?;
                self.delivered(plugin, url)?;
            }
        }
        let key = HostMedia::cache_key(plugin, &source, want);
        let (paths, uid, id) = (self.paths.clone(), self.uid, plugin.id.clone());
        let dir = blocking(move || cache_dir(&paths, uid, &id)).await?;
        let (d2, k2) = (dir.clone(), key.clone());
        if let Some(hit) = blocking(move || Ok(cache_get(&d2, &k2))).await? {
            return Ok(hit);
        }
        let bytes = match source {
            Source::Asset(p) => HostMedia::asset_bytes(plugin, p).await?,
            Source::Data(hex) => self.data_bytes(plugin, &hex)?,
            Source::Remote(url) => {
                let _permit = self.admit(&plugin.id).await?;
                // A queued request whose image left every delivered tree is dropped.
                self.delivered(plugin, &url)?;
                self.fetch_remote(plugin, &url).await?
            }
        };
        let img = self.encode(bytes, want).await?;
        let stored = img.clone();
        blocking(move || {
            cache_put(&dir, &key, &stored);
            Ok(())
        })
        .await?;
        Ok(img)
    }

    async fn reencode(&self, bytes: Vec<u8>, want: ImageWant) -> RpcResult<EncodedImage> {
        self.encode(bytes, want).await
    }

    fn health(&self) -> MediaHealth {
        self.health.lock().unwrap_or_else(|p| p.into_inner()).snapshot(self.settings.enabled)
    }
}

/// A PNG of `w`×`h` RGBA pixels (tests and fixtures).
pub fn tiny_png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut crc = flate2::Crc::new();
        crc.update(ty);
        crc.update(data);
        out.extend_from_slice(ty);
        out.extend_from_slice(data);
        out.extend_from_slice(&crc.sum().to_be_bytes());
    }
    let row: Vec<u8> = std::iter::once(0u8).chain(rgba.iter().copied().cycle().take(4 * w as usize)).collect();
    let raw = row.repeat(h as usize);
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = z.write_all(&raw);
    let idat = z.finish().unwrap_or_default();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &idat);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::net::{EgressConfig, StaticResolver};
    use crate::broker::test_support::{tls, Env};

    const M: &str = r#"{"manifestVersion":1,"id":"io.example.media.test","name":"M","version":"1.0.0",
        "description":"d","api":"^1.1","permissions":["network"],"network":["api.example.com"],
        "media":{"images":["img.example.com","cdn.example.com","@steam-media"]}}"#;

    /// The real worker's files, or `None` (the test is skipped) when they are not built.
    fn worker_files() -> Option<(PathBuf, PathBuf)> {
        let profile = std::env::current_exe().ok()?.parent()?.parent()?.to_owned();
        let exec = std::env::var_os("BATHYS_TEST_SANDBOX")
            .map(PathBuf::from)
            .unwrap_or_else(|| profile.join("bathys-sandbox"));
        let wasm = std::env::var_os("BATHYS_TEST_MEDIA_WASM")
            .map(PathBuf::from)
            .unwrap_or_else(|| profile.parent().unwrap().join("wasm32-wasip1/release/bathys-media.wasm"));
        (exec.is_file() && wasm.is_file()).then_some((exec, wasm))
    }

    fn settings(exec: PathBuf, wasm: PathBuf) -> MediaSettings {
        MediaSettings {
            enabled: true,
            exec,
            media_wasm: wasm,
            bwrap: bathys_sandbox::probe::find_in_path("bwrap"),
            cgroup_scope: false,
        }
    }

    #[test]
    fn eviction_drops_the_least_recently_used() {
        let d = tempfile::tempdir().unwrap();
        let t0 = SystemTime::now() - Duration::from_secs(100);
        for (i, name) in ["old", "mid", "new"].iter().enumerate() {
            let p = d.path().join(name);
            std::fs::write(&p, vec![0u8; 400]).unwrap();
            let f = std::fs::OpenOptions::new().write(true).open(&p).unwrap();
            f.set_modified(t0 + Duration::from_secs(10 * i as u64)).unwrap();
        }
        evict(d.path(), 900);
        let mut left: Vec<String> =
            std::fs::read_dir(d.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        assert_eq!(left, vec!["mid", "new"]);
    }

    /// §3.2: `@steam-media`'s members ship in `media-groups.json`. Image requests use the same
    /// members as consent, the CSP and the delivered-tree rules: a host the file adds loads, a
    /// built-in host the file leaves out does not.
    #[tokio::test]
    async fn remote_images_follow_the_shipped_media_groups() {
        const STEAM: &str = r#"{"manifestVersion":1,"id":"io.example.media.groups","name":"G","version":"1.0.0",
            "description":"d","api":"^1.1","media":{"images":["@steam-media"]}}"#;
        let first = Env::new();
        let file = first.ctx.paths().media_groups_file();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            r#"{"schema":"bathysphere.media-groups/1","groups":{"@steam-media":["cdn.fastly.steamstatic.com","media.newcdn-steamstatic.com"]}}"#,
        )
        .unwrap();
        // The host starts with the file in place.
        let env = Env::reuse(first);
        let c = env.call_ctx(STEAM, &[]);
        let media = env.ctx.svc().media.clone();
        let (added, kept, dropped) = (
            "https://media.newcdn-steamstatic.com/a.png",
            "https://cdn.fastly.steamstatic.com/a.png",
            "https://shared.akamai.steamstatic.com/a.png",
        );
        for u in [added, kept, dropped] {
            env.sup.deliver(u, true);
        }
        let not_listed = |e: &crate::types::RpcError| e.code == ErrorCode::Eperm && e.message.contains("media.images");
        for u in [added, kept] {
            let e = media.plugin_image(&c.plugin, u).await.unwrap_err();
            assert!(!not_listed(&e), "{u} is a member of the shipped group: {e:?}");
        }
        let e = media.plugin_image(&c.plugin, dropped).await.unwrap_err();
        assert!(not_listed(&e), "{dropped} is not in the shipped group: {e:?}");
    }

    #[tokio::test]
    async fn references_are_checked_before_anything_is_read_or_fetched() {
        let env = Env::new();
        let c = env.call_ctx(M, &[]);
        let media = env.ctx.svc().media.clone();
        for (r, code) in [
            ("asset:main.js", ErrorCode::Eperm),
            ("asset:../x.png", ErrorCode::Eperm),
            ("data-sha256:xyz", ErrorCode::Eperm),
            ("file:///etc/passwd", ErrorCode::Eperm),
            ("https://evil.example.com/a.png", ErrorCode::Eperm),
            ("https://img.example.com:8443/a.png", ErrorCode::Eperm),
            ("https://img.example.com/not-delivered.png", ErrorCode::Eperm),
            (&format!("data-sha256:{}", "0".repeat(64)), ErrorCode::Eperm),
        ] {
            assert_eq!(media.plugin_image(&c.plugin, r).await.unwrap_err().code, code, "{r}");
        }
        // Delivered and allowed, but the test host has no media worker.
        env.sup.deliver("https://img.example.com/ok.png", true);
        let e = media.plugin_image(&c.plugin, "asset:assets/icon.png").await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enoent, "no package");
        let e = media.reencode(tiny_png(2, 2, [1, 2, 3, 255]), ImageWant::Png).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enotsup);
        let e = media.reencode(vec![0u8; MAX_IMAGE_BYTES + 1], ImageWant::Auto).await.unwrap_err();
        assert!(matches!(e.code, ErrorCode::Enotsup | ErrorCode::Equota));
    }

    /// WHEN-MEDIA (§3.2, §6.4): a `media.images` hostname that is also a `when` network entry
    /// (EnhancedGV's hasheous.org behind `nonSteamSources`) loads only while the toggle is on.
    /// Refused with it off (its default), nothing is fetched; with it on the image is fetched
    /// (this host has no media worker, so re-encoding is `ENOTSUP`).
    #[tokio::test]
    async fn a_when_gated_media_host_loads_only_while_its_toggle_is_on() {
        const GATED: &str = r#"{"manifestVersion":1,"id":"io.example.media.gated","name":"G","version":"1.0.0",
            "description":"d","api":"^1.1","permissions":["network"],
            "network":[{"host":"store.example.com"},{"host":"hasheous.org","reason":"r","when":"nonSteamSources"}],
            "media":{"images":["hasheous.org","store.example.com"]},
            "settings":[{"key":"nonSteamSources","type":"toggle","label":"Look up emulated games","default":false}]}"#;
        let png = tiny_png(2, 2, [1, 2, 3, 255]);
        let srv = tls::serve(&["hasheous.org", "store.example.com"], move |t| match t {
            "/logo.png" | "/steam.png" => {
                [format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", png.len()).into_bytes(), png.clone()].concat()
            }
            "/to-gated" => {
                b"HTTP/1.1 302 Found\r\nLocation: https://hasheous.org/logo.png\r\nContent-Length: 0\r\n\r\n".to_vec()
            }
            _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
        })
        .await;
        let resolver = Arc::new(StaticResolver::default());
        for h in ["hasheous.org", "store.example.com"] {
            resolver.set(h, vec![tls::LOCAL]);
        }
        let egress = EgressConfig::for_tests(resolver, vec![srv.ca.clone()], srv.port, vec![tls::LOCAL]);
        let env = Env::with_config(move |cfg| cfg.egress = egress);
        let c = env.call_ctx(GATED, &[]);
        let media = env.ctx.svc().media.clone();
        let (gated, plain, via) = (
            "https://hasheous.org/logo.png",
            "https://store.example.com/steam.png",
            "https://store.example.com/to-gated",
        );
        for u in [gated, plain, via] {
            env.sup.deliver(u, true);
        }

        let e = media.plugin_image(&c.plugin, gated).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Eperm, "{e:?}");
        assert!(e.message.contains("turned off"), "{e:?}");
        // An ungated host of the same plugin is fetched; a redirect to the gated host is not.
        assert_eq!(media.plugin_image(&c.plugin, plain).await.unwrap_err().code, ErrorCode::Enotsup);
        assert_eq!(media.plugin_image(&c.plugin, via).await.unwrap_err().code, ErrorCode::Eperm);
        assert_eq!(srv.targets.lock().unwrap().clone(), vec!["/steam.png", "/to-gated"], "nothing gated fetched");

        env.ctx.set_plugin_setting(&c.plugin.manifest, "nonSteamSources", &serde_json::json!(true)).unwrap();
        assert_eq!(media.plugin_image(&c.plugin, gated).await.unwrap_err().code, ErrorCode::Enotsup, "fetched");
        assert_eq!(srv.targets.lock().unwrap().last().map(String::as_str), Some("/logo.png"));

        // Off again: refused before any cache or network use.
        env.ctx.set_plugin_setting(&c.plugin.manifest, "nonSteamSources", &serde_json::json!(false)).unwrap();
        let n = srv.targets.lock().unwrap().len();
        assert_eq!(media.plugin_image(&c.plugin, gated).await.unwrap_err().code, ErrorCode::Eperm);
        assert_eq!(srv.targets.lock().unwrap().len(), n);
    }

    #[tokio::test]
    async fn assets_data_urls_and_remote_images_are_reencoded_and_cached() {
        let Some((exec, wasm)) = worker_files() else {
            eprintln!("SKIPPED: bathys-sandbox or bathys-media.wasm is not built (cargo build -p bathys-media --target wasm32-wasip1 --release)");
            return;
        };
        let png = tiny_png(4, 3, [10, 20, 30, 128]);
        let opaque = tiny_png(5, 5, [200, 100, 50, 255]);
        let (p2, o2) = (png.clone(), opaque.clone());
        let srv = tls::serve(&["img.example.com", "cdn.example.com", "elsewhere.example.com"], move |t| {
            let ok = |b: &[u8]| {
                [format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", b.len()).into_bytes(), b.to_vec()].concat()
            };
            let to = |l: &str| format!("HTTP/1.1 302 Found\r\nLocation: {l}\r\nContent-Length: 0\r\n\r\n").into_bytes();
            match t {
                "/a.png" => to("https://cdn.example.com/b.png"),
                "/b.png" => ok(&p2),
                "/opaque" => ok(&o2),
                "/away" => to("https://elsewhere.example.com/x.png"),
                "/loop" => to("/loop"),
                "/html" => ok(b"<html>not an image</html>"),
                _ => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".to_vec(),
            }
        })
        .await;
        let resolver = Arc::new(StaticResolver::default());
        for h in ["img.example.com", "cdn.example.com", "elsewhere.example.com"] {
            resolver.set(h, vec![tls::LOCAL]);
        }
        let egress = EgressConfig::for_tests(resolver, vec![srv.ca.clone()], srv.port, vec![tls::LOCAL]);
        let env = Env::with_config(move |cfg| {
            cfg.media = settings(exec, wasm);
            cfg.egress = egress;
        });
        let pkg = env.root().join("pkg");
        std::fs::create_dir_all(pkg.join("assets")).unwrap();
        std::fs::write(pkg.join("assets/icon.png"), &png).unwrap();
        std::fs::write(pkg.join("assets/fake.png"), b"GIF89a but not really").unwrap();
        let c = env.call_ctx_in(M, &[], &pkg);
        let media = env.ctx.svc().media.clone();

        let img = match media.plugin_image(&c.plugin, "asset:assets/icon.png").await {
            Err(e) if e.code == ErrorCode::Enotsup => {
                eprintln!("SKIPPED: no sandbox isolation on this machine ({})", e.message);
                return;
            }
            r => r.unwrap(),
        };
        assert_eq!((img.mime, img.width, img.height), ("image/png", 4, 3), "alpha → PNG");
        assert!(img.bytes.starts_with(b"\x89PNG"));
        let cache = env.ctx.paths().media_cache_dir(&c.plugin.id);
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1, "cached");
        let again = media.plugin_image(&c.plugin, "asset:assets/icon.png").await.unwrap();
        assert_eq!(again, img, "served from the cache");
        assert_eq!(media.plugin_image(&c.plugin, "asset:assets/fake.png").await.unwrap_err().code, ErrorCode::Einval);

        let url = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(&opaque));
        let hex = env.sup.deliver_data(&url);
        let img = media.plugin_image(&c.plugin, &format!("data-sha256:{hex}")).await.unwrap();
        assert_eq!((img.mime, img.width), ("image/webp", 5), "opaque → WebP");

        // Remote: one redirect to another allowed host, then the image.
        for u in ["/a.png", "/opaque", "/away", "/loop", "/html", "/missing"] {
            env.sup.deliver(&format!("https://img.example.com{u}"), true);
        }
        let img = media.plugin_image(&c.plugin, "https://img.example.com/a.png").await.unwrap();
        assert_eq!((img.mime, img.width, img.height), ("image/png", 4, 3));
        assert_eq!(srv.targets.lock().unwrap().clone(), vec!["/a.png", "/b.png"]);
        media.plugin_image(&c.plugin, "https://img.example.com/a.png").await.unwrap();
        assert_eq!(srv.targets.lock().unwrap().len(), 2, "the second request is a cache hit");
        for (u, code) in [
            ("/away", ErrorCode::Eperm),
            ("/loop", ErrorCode::Enet),
            ("/html", ErrorCode::Einval),
            ("/missing", ErrorCode::Enoent),
        ] {
            let e = media.plugin_image(&c.plugin, &format!("https://img.example.com{u}")).await.unwrap_err();
            assert_eq!(e.code, code, "{u}");
        }
        // Artwork re-encoding always gives PNG.
        let img = media.reencode(opaque.clone(), ImageWant::Png).await.unwrap();
        assert_eq!(img.mime, "image/png");
        // health.media: the worker runs until its idle stop; cache hits and refusals before
        // decoding are not counted, the fake PNG and the HTML page are errors.
        let h = media.health();
        assert_eq!(h.state, MediaState::Running, "{h:?}");
        assert_eq!((h.images, h.errors, h.timeouts, h.reason), (4, 2, 0, None));
    }

    /// MD-HEALTH-STATUS: without a media worker `health.media` is unavailable with the reason; a
    /// worker that cannot start counts the failed image and its first state change sends
    /// `health.changed`.
    #[tokio::test]
    async fn media_health_reports_the_worker_state_and_counters() {
        let env = Env::new();
        let h = env.ctx.svc().media.health();
        assert_eq!((h.state, h.reason.as_deref()), (MediaState::Unavailable, Some("no media worker is configured")));
        assert_eq!((h.images, h.errors, h.timeouts), (0, 0, 0));

        let d = tempfile::tempdir().unwrap();
        let missing = d.path().join("missing");
        let env =
            Env::with_config(|cfg| cfg.media = settings(missing.join("bathys-sandbox"), missing.join("media.wasm")));
        let mut bus = env.ctx.subscribe("test");
        assert_eq!(env.ctx.svc().media.health().state, MediaState::Idle, "nothing started yet");
        let e = env.ctx.svc().media.reencode(tiny_png(1, 1, [0, 0, 0, 255]), ImageWant::Png).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Enotsup);
        let h = env.ctx.svc().media.health();
        assert_ne!(h.state, MediaState::Running, "{h:?}");
        assert_eq!((h.images, h.errors, h.timeouts), (0, 1, 0));
        let e = env.ctx.svc().media.reencode(vec![0; MAX_IMAGE_BYTES + 1], ImageWant::Auto).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Equota);
        assert_eq!(env.ctx.svc().media.health().errors, 2, "too large counts as an error");
        let got = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Some(crate::events::Received::Event(crate::events::Event::HealthChanged)) = bus.recv().await {
                    return;
                }
            }
        })
        .await;
        assert!(got.is_ok(), "health.changed after the first state change");
    }
}
