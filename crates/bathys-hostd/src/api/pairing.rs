// SPDX-License-Identifier: GPL-2.0-or-later
//! Remote (phone) pairing and device tokens (§8.5). Owner: M4.
//!
//! - `remote.pair.start` (trusted): a fresh 6-digit code (CSPRNG, leading zeros kept), valid
//!   2 minutes; starting again replaces the active code.
//! - `remote.pair.complete` (unpaired LAN connections only): at most
//!   [`PAIRING_ATTEMPTS_PER_MINUTE`] attempts per minute on the whole LAN port, counted before
//!   anything else is checked (`ERATE` beyond); after [`PAIRING_MAX_WRONG`] wrong codes the
//!   code is spent; the right code is spent too and yields a device id and a 256-bit token, of
//!   which only the SHA-256 is stored.
//! - Device tokens expire after 30 days unused; `remote.revoke` (trusted) removes a device.
//! - Devices live in `state/remote-devices.json` (0600, atomic writes). `lastSeen` is kept in
//!   memory on every request and written at most every [`LAST_SEEN_WRITE_EVERY_MS`].

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::time::Instant;

use bathys_proto::api::{
    PairingCode, RemoteDevice, RemotePairComplete, RemotePairStart, DEVICE_TOKEN_IDLE_MS, PAIRING_ATTEMPTS_PER_MINUTE,
    PAIRING_CODE_TTL_MS, PAIRING_MAX_WRONG,
};

use super::auth::ct_eq;
use crate::ctx::Clock;
use crate::types::{internal, rpc_err, ErrorCode, RpcResult};
use crate::util::{fs as ufs, random};

/// `schema` of `state/remote-devices.json`.
pub const DEVICES_SCHEMA: &str = "bathysphere.remote-devices/1";
/// Most paired devices.
pub const MAX_DEVICES: usize = 32;
/// `lastSeen` is written to disk at most this often per device (it is only used for the
/// 30-day expiry).
pub const LAST_SEEN_WRITE_EVERY_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeviceRecord {
    device_id: String,
    name: String,
    paired_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_seen: Option<u64>,
    /// SHA-256 of the token, lowercase hex.
    token_sha256: String,
}

impl DeviceRecord {
    fn last_use(&self) -> u64 {
        self.last_seen.unwrap_or(self.paired_at).max(self.paired_at)
    }

    fn expired(&self, now_ms: u64) -> bool {
        now_ms.saturating_sub(self.last_use()) > DEVICE_TOKEN_IDLE_MS
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct DevicesFile {
    schema: String,
    devices: Vec<DeviceRecord>,
}

#[derive(Debug)]
struct ActiveCode {
    code: String,
    expires_ms: u64,
    wrong: u32,
}

#[derive(Debug, Default)]
struct Inner {
    code: Option<ActiveCode>,
    attempts: VecDeque<Instant>,
    devices: Vec<DeviceRecord>,
    written_last_seen: std::collections::BTreeMap<String, u64>,
}

/// Pairing state and paired devices.
#[derive(Debug)]
pub struct Pairing {
    file: PathBuf,
    inner: Mutex<Inner>,
}

fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

impl Pairing {
    /// Load the devices from `file` (a missing file is no devices; an unreadable one is
    /// logged and treated as no devices: fail closed, every phone pairs again).
    pub fn load(file: PathBuf) -> Pairing {
        let devices = match ufs::read_limited(&file, 1024 * 1024) {
            Ok(bytes) => match serde_json::from_slice::<DevicesFile>(&bytes) {
                Ok(f) if f.schema == DEVICES_SCHEMA => f.devices,
                Ok(_) | Err(_) => {
                    tracing::error!(file = %file.display(), "remote-devices.json is invalid; every device must pair again");
                    Vec::new()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => {
                tracing::error!(file = %file.display(), error = %e, "cannot read remote-devices.json; every device must pair again");
                Vec::new()
            }
        };
        let written_last_seen = devices.iter().map(|d| (d.device_id.clone(), d.last_use())).collect();
        Pairing { file, inner: Mutex::new(Inner { devices, written_last_seen, ..Inner::default() }) }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn save(&self, inner: &mut Inner) -> std::io::Result<()> {
        let f = DevicesFile { schema: DEVICES_SCHEMA.into(), devices: inner.devices.clone() };
        let mut bytes = serde_json::to_vec_pretty(&f).map_err(std::io::Error::other)?;
        bytes.push(b'\n');
        ufs::write_atomic(&self.file, &bytes, bathys_proto::paths::SECRET_FILE_MODE)?;
        inner.written_last_seen = inner.devices.iter().map(|d| (d.device_id.clone(), d.last_use())).collect();
        Ok(())
    }

    /// Drop expired devices; returns their ids (their sessions and connections end).
    pub fn expire(&self, now_ms: u64) -> Vec<String> {
        let mut inner = self.lock();
        let gone: Vec<String> =
            inner.devices.iter().filter(|d| d.expired(now_ms)).map(|d| d.device_id.clone()).collect();
        if !gone.is_empty() {
            inner.devices.retain(|d| !d.expired(now_ms));
            if let Err(e) = self.save(&mut inner) {
                tracing::error!(error = %e, "cannot write remote-devices.json");
            }
            tracing::info!(count = gone.len(), "remote device tokens expired");
        }
        gone
    }

    /// `remote.pair.start`: a new code for `fingerprint` (the LAN certificate's).
    pub fn start(&self, clock: &dyn Clock, fingerprint: String) -> RpcResult<RemotePairStart> {
        let n =
            random::try_below(1_000_000).map_err(|e| internal(format!("no random source for a pairing code: {e}")))?;
        let code = PairingCode::from_number(n).map_err(|_| internal("pairing code out of range"))?;
        let expires_ms = clock.now_ms().saturating_add(PAIRING_CODE_TTL_MS);
        self.lock().code = Some(ActiveCode { code: code.as_str().to_owned(), expires_ms, wrong: 0 });
        tracing::info!("remote pairing started");
        Ok(RemotePairStart { code, expires_at: expires_ms, fingerprint })
    }

    /// `remote.pair.complete {code, deviceName}`; `now` is monotonic time for the rate limit.
    pub fn complete(
        &self,
        clock: &dyn Clock,
        now: Instant,
        code: &PairingCode,
        device_name: &str,
    ) -> RpcResult<RemotePairComplete> {
        let mut inner = self.lock();
        // §8.2: 10 attempts per minute, whatever they carry.
        while inner.attempts.front().is_some_and(|t| now.saturating_duration_since(*t) >= Duration::from_secs(60)) {
            inner.attempts.pop_front();
        }
        if inner.attempts.len() >= PAIRING_ATTEMPTS_PER_MINUTE as usize {
            return Err(rpc_err(ErrorCode::Erate, "too many pairing attempts; wait a minute"));
        }
        inner.attempts.push_back(now);
        let now_ms = clock.now_ms();
        let refused =
            || rpc_err(ErrorCode::Eperm, "this pairing code is not valid; start pairing again in Bathysphere Home");
        let Some(active) = inner.code.as_mut() else { return Err(refused()) };
        if now_ms > active.expires_ms {
            inner.code = None;
            return Err(refused());
        }
        if !ct_eq(active.code.as_bytes(), code.as_str().as_bytes()) {
            active.wrong += 1;
            if active.wrong >= PAIRING_MAX_WRONG {
                inner.code = None;
                tracing::warn!("pairing code spent after {PAIRING_MAX_WRONG} wrong tries");
            }
            return Err(refused());
        }
        // The right code is spent too.
        inner.code = None;
        inner.devices.retain(|d| !d.expired(now_ms));
        if inner.devices.len() >= MAX_DEVICES {
            return Err(rpc_err(
                ErrorCode::Equota,
                format!("at most {MAX_DEVICES} devices can be paired; remove one first"),
            ));
        }
        let device_id = random::try_hex(16).map_err(|e| internal(format!("no random source: {e}")))?;
        let token = random::try_hex(bathys_proto::paths::TOKEN_BYTES)
            .map_err(|e| internal(format!("no random source: {e}")))?;
        inner.devices.push(DeviceRecord {
            device_id: device_id.clone(),
            name: device_name.to_owned(),
            paired_at: now_ms,
            last_seen: None,
            token_sha256: token_hash(&token),
        });
        if let Err(e) = self.save(&mut inner) {
            inner.devices.retain(|d| d.device_id != device_id);
            return Err(internal(format!("cannot write remote-devices.json: {e}")));
        }
        tracing::info!(device = %device_id, "remote device paired");
        Ok(RemotePairComplete { device_id, token })
    }

    /// The device a token belongs to (constant-time comparison of hashes; an expired device is
    /// refused). Marks the device as seen.
    pub fn authenticate(&self, clock: &dyn Clock, token: &str) -> Option<String> {
        let h = token_hash(token);
        let now_ms = clock.now_ms();
        let id = {
            let inner = self.lock();
            let mut found = None;
            for d in &inner.devices {
                if ct_eq(d.token_sha256.as_bytes(), h.as_bytes()) && !d.expired(now_ms) {
                    found = Some(d.device_id.clone());
                }
            }
            found
        }?;
        self.touch(clock, &id).then_some(id)
    }

    /// The device made a request now: `false` when it is gone or expired (its connection ends).
    pub fn touch(&self, clock: &dyn Clock, device_id: &str) -> bool {
        let now_ms = clock.now_ms();
        let mut inner = self.lock();
        let Some(d) = inner.devices.iter_mut().find(|d| d.device_id == device_id) else { return false };
        if d.expired(now_ms) {
            return false;
        }
        d.last_seen = Some(now_ms);
        let written = inner.written_last_seen.get(device_id).copied().unwrap_or(0);
        if now_ms.saturating_sub(written) >= LAST_SEEN_WRITE_EVERY_MS {
            if let Err(e) = self.save(&mut inner) {
                tracing::warn!(error = %e, "cannot write remote-devices.json");
            }
        }
        true
    }

    /// `remote.devices`.
    pub fn devices(&self, clock: &dyn Clock) -> Vec<RemoteDevice> {
        let now_ms = clock.now_ms();
        self.lock()
            .devices
            .iter()
            .filter(|d| !d.expired(now_ms))
            .map(|d| RemoteDevice {
                device_id: d.device_id.clone(),
                name: d.name.clone(),
                paired_at: d.paired_at,
                last_seen: d.last_seen,
            })
            .collect()
    }

    /// `remote.revoke {deviceId}`. Errors: `ENOENT` (unknown device).
    pub fn revoke(&self, device_id: &str) -> RpcResult<()> {
        let mut inner = self.lock();
        let before = inner.devices.len();
        inner.devices.retain(|d| d.device_id != device_id);
        if inner.devices.len() == before {
            return Err(rpc_err(ErrorCode::Enoent, "no paired device has this id"));
        }
        self.save(&mut inner).map_err(|e| internal(format!("cannot write remote-devices.json: {e}")))?;
        tracing::info!(device = %device_id, "remote device revoked");
        Ok(())
    }

    /// Is a pairing code active (not spent, not expired)?
    pub fn code_active(&self, clock: &dyn Clock) -> bool {
        self.lock().code.as_ref().is_some_and(|c| clock.now_ms() <= c.expires_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::FakeClock;

    fn setup() -> (tempfile::TempDir, Pairing, FakeClock) {
        let d = tempfile::tempdir().unwrap();
        let p = Pairing::load(d.path().join("remote-devices.json"));
        (d, p, FakeClock::new(1_700_000_000_000))
    }

    fn wrong(code: &PairingCode) -> PairingCode {
        let n: u32 = code.as_str().parse().unwrap();
        PairingCode::from_number((n + 1) % 1_000_000).unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn right_code_pairs_once_and_token_is_stored_hashed() {
        let (d, p, clock) = setup();
        let s = p.start(&clock, "AA".into()).unwrap();
        assert_eq!(s.code.as_str().len(), 6);
        assert_eq!(s.expires_at, clock.now_ms() + PAIRING_CODE_TTL_MS);
        let r = p.complete(&clock, Instant::now(), &s.code, "Phone").unwrap();
        assert_eq!(r.token.len(), 64);
        let file = std::fs::read_to_string(d.path().join("remote-devices.json")).unwrap();
        assert!(!file.contains(&r.token), "the token is never stored");
        assert!(file.contains(&token_hash(&r.token)));
        use std::os::unix::fs::MetadataExt;
        assert_eq!(std::fs::metadata(d.path().join("remote-devices.json")).unwrap().mode() & 0o777, 0o600);
        assert_eq!(p.authenticate(&clock, &r.token), Some(r.device_id.clone()));
        assert_eq!(p.authenticate(&clock, "0".repeat(64).as_str()), None);
        // Spent: the same code does not pair a second device.
        assert_eq!(p.complete(&clock, Instant::now(), &s.code, "Other").unwrap_err().code, ErrorCode::Eperm);
        // Reloaded from disk.
        let p2 = Pairing::load(d.path().join("remote-devices.json"));
        assert_eq!(p2.authenticate(&clock, &r.token), Some(r.device_id));
    }

    #[tokio::test(start_paused = true)]
    async fn five_wrong_codes_spend_the_code() {
        let (_d, p, clock) = setup();
        let s = p.start(&clock, "AA".into()).unwrap();
        for _ in 0..PAIRING_MAX_WRONG {
            assert_eq!(p.complete(&clock, Instant::now(), &wrong(&s.code), "x").unwrap_err().code, ErrorCode::Eperm);
        }
        assert!(!p.code_active(&clock));
        assert_eq!(p.complete(&clock, Instant::now(), &s.code, "x").unwrap_err().code, ErrorCode::Eperm, "spent");
    }

    #[tokio::test(start_paused = true)]
    async fn ten_attempts_per_minute() {
        let (_d, p, clock) = setup();
        let mut s = p.start(&clock, "AA".into()).unwrap();
        let t0 = Instant::now();
        for i in 0..PAIRING_ATTEMPTS_PER_MINUTE {
            if i % 4 == 0 {
                s = p.start(&clock, "AA".into()).unwrap();
            }
            assert_eq!(p.complete(&clock, t0, &wrong(&s.code), "x").unwrap_err().code, ErrorCode::Eperm);
        }
        // The 11th attempt in the minute is refused before the code is even looked at.
        s = p.start(&clock, "AA".into()).unwrap();
        assert_eq!(p.complete(&clock, t0 + Duration::from_secs(59), &s.code, "x").unwrap_err().code, ErrorCode::Erate);
        assert!(p.code_active(&clock), "a rate-limited attempt does not touch the code");
        assert!(p.complete(&clock, t0 + Duration::from_secs(60), &s.code, "x").is_ok());
    }

    #[tokio::test(start_paused = true)]
    async fn codes_expire_and_tokens_expire_unused() {
        let (_d, p, clock) = setup();
        let s = p.start(&clock, "AA".into()).unwrap();
        clock.advance(Duration::from_millis(PAIRING_CODE_TTL_MS + 1));
        assert_eq!(p.complete(&clock, Instant::now(), &s.code, "x").unwrap_err().code, ErrorCode::Eperm);
        let s = p.start(&clock, "AA".into()).unwrap();
        let r = p.complete(&clock, Instant::now(), &s.code, "x").unwrap();
        clock.advance(Duration::from_millis(DEVICE_TOKEN_IDLE_MS - 1));
        assert!(p.authenticate(&clock, &r.token).is_some(), "used just in time: the idle clock restarts");
        clock.advance(Duration::from_millis(DEVICE_TOKEN_IDLE_MS + 1));
        assert!(p.authenticate(&clock, &r.token).is_none());
        assert_eq!(p.expire(clock.now_ms()), vec![r.device_id]);
        assert!(p.devices(&clock).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn revoke() {
        let (_d, p, clock) = setup();
        let s = p.start(&clock, "AA".into()).unwrap();
        let r = p.complete(&clock, Instant::now(), &s.code, "Phone").unwrap();
        assert_eq!(p.devices(&clock).len(), 1);
        p.revoke(&r.device_id).unwrap();
        assert!(p.authenticate(&clock, &r.token).is_none());
        assert_eq!(p.revoke(&r.device_id).unwrap_err().code, ErrorCode::Enoent);
    }
}
