// SPDX-License-Identifier: GPL-2.0-or-later
//! Signing keys for `bathys-catalog`: Ed25519 software keys (PKCS#8 PEM files), public keys of
//! offline keys, signing and the key-ceremony signing requests.
//!
//! Software keys are for tests, CI's online roles (snapshot, timestamp) and the release job
//! (targets, `plugins`). Root keys are offline (§9.1: root 3-of-5): `bathys-catalog init
//! --ceremony` writes a signing request; each key holder signs it on their offline machine with
//! `bathys-catalog sign --request … --key …` (or any Ed25519 tool that signs the request's
//! canonical bytes, e.g. `openssl pkeyutl -sign -rawin`), and the signatures are attached with
//! `bathys-catalog sign <repo> --root-signature …`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tough::schema::decoded::{Decoded, Hex};
use tough::schema::key::{Ed25519Key, Ed25519Scheme, Key};
use tough::schema::Signature;

/// DER prefix of an Ed25519 SubjectPublicKeyInfo (RFC 8410).
const ED25519_SPKI_PREFIX: [u8; 12] = [
    0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
];

/// The TUF key object of an Ed25519 public key.
pub fn ed25519_key(public: &[u8]) -> Key {
    Key::Ed25519 {
        keyval: Ed25519Key {
            public: Decoded::from(public.to_vec()),
            _extra: HashMap::new(),
        },
        scheme: Ed25519Scheme::Ed25519,
        _extra: HashMap::new(),
    }
}

/// The TUF key id of a key.
pub fn key_id(key: &Key) -> anyhow::Result<Decoded<Hex>> {
    key.key_id().map_err(|e| anyhow!("key id: {e}"))
}

/// A software Ed25519 signing key.
#[derive(Debug)]
pub struct SoftKey {
    pair: Ed25519KeyPair,
    key: Key,
    keyid: Decoded<Hex>,
    /// Where it was loaded from, if from a file.
    pub path: Option<PathBuf>,
}

impl SoftKey {
    /// Generate a key; returns it and its PKCS#8 PEM.
    pub fn generate() -> anyhow::Result<(SoftKey, String)> {
        let doc = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| anyhow!("key generation failed"))?;
        let pem = pem::encode(&pem::Pem::new("PRIVATE KEY", doc.as_ref().to_vec()));
        Ok((SoftKey::from_pkcs8(doc.as_ref())?, pem))
    }

    /// From PKCS#8 DER.
    pub fn from_pkcs8(der: &[u8]) -> anyhow::Result<SoftKey> {
        let pair = Ed25519KeyPair::from_pkcs8(der)
            .map_err(|e| anyhow!("not an Ed25519 PKCS#8 key: {e}"))?;
        let key = ed25519_key(pair.public_key().as_ref());
        let keyid = key_id(&key)?;
        Ok(SoftKey {
            pair,
            key,
            keyid,
            path: None,
        })
    }

    /// From a PEM (`PRIVATE KEY`) or raw PKCS#8 DER file.
    pub fn load(path: &Path) -> anyhow::Result<SoftKey> {
        let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
        let der = match pem::parse(&bytes) {
            Ok(p) if p.tag() == "PRIVATE KEY" => p.contents().to_vec(),
            Ok(p) => bail!(
                "{}: PEM `{}` is not a PKCS#8 private key",
                path.display(),
                p.tag()
            ),
            Err(_) => bytes,
        };
        let mut k = SoftKey::from_pkcs8(&der).with_context(|| path.display().to_string())?;
        k.path = Some(path.to_path_buf());
        Ok(k)
    }

    /// The TUF public key.
    pub fn tuf_key(&self) -> &Key {
        &self.key
    }

    /// The TUF key id.
    pub fn keyid(&self) -> &Decoded<Hex> {
        &self.keyid
    }

    /// Sign `msg` (canonical JSON of a role).
    pub fn sign(&self, msg: &[u8]) -> Signature {
        Signature {
            keyid: self.keyid.clone(),
            sig: Decoded::from(self.pair.sign(msg).as_ref().to_vec()),
        }
    }

    /// The public key as PEM (`PUBLIC KEY`, SPKI).
    pub fn public_pem(&self) -> String {
        let mut der = ED25519_SPKI_PREFIX.to_vec();
        der.extend_from_slice(self.pair.public_key().as_ref());
        pem::encode(&pem::Pem::new("PUBLIC KEY", der))
    }
}

/// Read a public key: PEM SPKI (`PUBLIC KEY`, as `openssl pkey -pubout` writes), a TUF key object
/// (JSON), or 64 hex characters of a raw Ed25519 key.
pub fn load_public(path: &Path) -> anyhow::Result<Key> {
    let bytes = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    if let Ok(p) = pem::parse(&bytes) {
        if p.tag() == "PUBLIC KEY"
            && p.contents().len() == 44
            && p.contents()[..12] == ED25519_SPKI_PREFIX
        {
            return Ok(ed25519_key(&p.contents()[12..]));
        }
        if p.tag() == "PRIVATE KEY" {
            return Ok(SoftKey::from_pkcs8(p.contents())?.key);
        }
        bail!("{}: not an Ed25519 public key", path.display());
    }
    let text = String::from_utf8_lossy(&bytes);
    let t = text.trim();
    if t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Ok(ed25519_key(&hex::decode(t)?));
    }
    serde_json::from_slice::<Key>(&bytes).with_context(|| {
        format!(
            "{}: not a public key (PEM, TUF JSON or hex)",
            path.display()
        )
    })
}

/// The keys available to a command (`--keys <dir>`: every `*.pem` private key in it).
#[derive(Debug, Default)]
pub struct KeyRing {
    keys: Vec<SoftKey>,
}

impl KeyRing {
    /// An empty ring.
    pub fn new() -> KeyRing {
        KeyRing::default()
    }

    /// Add a key.
    pub fn push(&mut self, k: SoftKey) {
        if self.get(k.keyid()).is_none() {
            self.keys.push(k);
        }
    }

    /// Load every PKCS#8 private key (`*.pem`, `*.pk8`) in `dir`. Public keys and other files are
    /// skipped.
    pub fn load_dir(dir: &Path) -> anyhow::Result<KeyRing> {
        let mut ring = KeyRing::new();
        let mut names: Vec<PathBuf> = std::fs::read_dir(dir)
            .with_context(|| format!("read {}", dir.display()))?
            .flatten()
            .map(|e| e.path())
            .collect();
        names.sort();
        for p in names {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !matches!(ext, "pem" | "pk8") {
                continue;
            }
            match SoftKey::load(&p) {
                Ok(k) => ring.push(k),
                Err(_) if std::fs::read_to_string(&p).is_ok_and(|s| s.contains("PUBLIC KEY")) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(ring)
    }

    /// The key with this id.
    pub fn get(&self, keyid: &Decoded<Hex>) -> Option<&SoftKey> {
        self.keys.iter().find(|k| k.keyid() == keyid)
    }

    /// Number of keys.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    /// No keys?
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
}

/// Sign `canonical` with every available key among `keyids`; at least `threshold` must be
/// available.
pub fn sign_with(
    role: &str,
    canonical: &[u8],
    keyids: &[Decoded<Hex>],
    threshold: u64,
    ring: &KeyRing,
) -> anyhow::Result<Vec<Signature>> {
    let sigs: Vec<Signature> = keyids
        .iter()
        .filter_map(|id| ring.get(id))
        .map(|k| k.sign(canonical))
        .collect();
    if (sigs.len() as u64) < threshold {
        bail!("{role} needs {threshold} signature(s) from its {} key(s); {} of them are available (--keys)", keyids.len(), sigs.len());
    }
    Ok(sigs)
}

fn is_zero(v: &u64) -> bool {
    *v == 0
}

/// Schema of a signing request.
pub const REQUEST_SCHEMA: &str = "bathysphere.signing-request/1";
/// Schema of a detached signature.
pub const SIGNATURE_SCHEMA: &str = "bathysphere.signature/1";

/// A key-ceremony signing request: what an offline key holder signs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SigningRequest {
    /// [`REQUEST_SCHEMA`].
    pub schema: String,
    /// Role (`root`).
    pub role: String,
    /// Version of the metadata being signed.
    pub version: u64,
    /// The exact bytes to sign (canonical JSON of the role), hex.
    pub canonical: String,
    /// sha256 of those bytes: compare it with the value read out at the ceremony.
    pub sha256: String,
    /// Key ids allowed to sign.
    pub keyids: Vec<String>,
    /// Signatures needed.
    pub threshold: u64,
    /// For a root update: the current root's root key ids, which must sign too (TUF 5.3.4).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_keyids: Vec<String>,
    /// Signatures needed from [`SigningRequest::previous_keyids`].
    #[serde(default, skip_serializing_if = "is_zero")]
    pub previous_threshold: u64,
    /// The role, readable (for the key holder to check before signing).
    pub readable: serde_json::Value,
}

/// A detached signature over a request's canonical bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DetachedSignature {
    /// [`SIGNATURE_SCHEMA`].
    pub schema: String,
    /// Role.
    pub role: String,
    /// Version signed.
    pub version: u64,
    /// sha256 of the signed bytes (must equal the request's).
    pub sha256: String,
    /// Key id.
    pub keyid: String,
    /// Signature, hex.
    pub sig: String,
}

impl SigningRequest {
    /// The bytes to sign.
    pub fn canonical_bytes(&self) -> anyhow::Result<Vec<u8>> {
        let b = hex::decode(&self.canonical).context("request canonical bytes are not hex")?;
        if hex::encode(Sha256::digest(&b)) != self.sha256 {
            bail!("signing request is damaged: its sha256 does not match its contents");
        }
        Ok(b)
    }

    /// Sign the request with an offline key (run on the offline machine).
    pub fn sign(&self, key: &SoftKey) -> anyhow::Result<DetachedSignature> {
        if self.schema != REQUEST_SCHEMA {
            bail!("not a {REQUEST_SCHEMA} file");
        }
        let id = hex::encode(key.keyid());
        if !self.keyids.contains(&id) && !self.previous_keyids.contains(&id) {
            bail!("key {id} is not one of the keys this request is for");
        }
        let bytes = self.canonical_bytes()?;
        let s = key.sign(&bytes);
        Ok(DetachedSignature {
            schema: SIGNATURE_SCHEMA.into(),
            role: self.role.clone(),
            version: self.version,
            sha256: self.sha256.clone(),
            keyid: id,
            sig: hex::encode(&s.sig),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generate_load_sign_verify() {
        let d = tempfile::tempdir().unwrap();
        let (k, pem) = SoftKey::generate().unwrap();
        let p = d.path().join("k.pem");
        std::fs::write(&p, &pem).unwrap();
        let back = SoftKey::load(&p).unwrap();
        assert_eq!(back.keyid(), k.keyid());
        let sig = k.sign(b"hello");
        let Key::Ed25519 { keyval, .. } = k.tuf_key() else {
            panic!("ed25519")
        };
        let pk = aws_lc_rs::signature::UnparsedPublicKey::new(
            &aws_lc_rs::signature::ED25519,
            keyval.public.to_vec(),
        );
        assert!(pk.verify(b"hello", &sig.sig).is_ok());
        assert!(pk.verify(b"hellO", &sig.sig).is_err());
        std::fs::write(d.path().join("k.pub.pem"), k.public_pem()).unwrap();
        assert_eq!(
            &load_public(&d.path().join("k.pub.pem")).unwrap(),
            k.tuf_key()
        );
        std::fs::write(
            d.path().join("k.json"),
            serde_json::to_vec(k.tuf_key()).unwrap(),
        )
        .unwrap();
        assert_eq!(&load_public(&d.path().join("k.json")).unwrap(), k.tuf_key());
        let ring = KeyRing::load_dir(d.path()).unwrap();
        assert_eq!(ring.len(), 1, "public key files are skipped");
        let ids = vec![k.keyid().clone()];
        assert_eq!(sign_with("x", b"m", &ids, 1, &ring).unwrap().len(), 1);
        assert!(sign_with("x", b"m", &ids, 2, &ring).is_err());
    }
}
