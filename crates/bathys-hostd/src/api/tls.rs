// SPDX-License-Identifier: GPL-2.0-or-later
//! The LAN port's TLS (§8.5). Owner: M4.
//!
//! A self-signed P-256 certificate is created the first time remote access needs it
//! (`state/remote-cert.pem` and `state/remote-key.pem`, both 0600, written atomically, key
//! first) and reused afterwards; Home shows its SHA-256 fingerprint next to the pairing code so
//! the user can compare it with what the phone's browser shows. The listener speaks TLS 1.3
//! only (rustls with the ring provider); there is no plaintext listener on the LAN.

use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};

use bathys_proto::api::format_fingerprint;
use bathys_proto::paths::{Paths, SECRET_FILE_MODE};

use crate::util::fs as ufs;

/// The LAN certificate and key.
#[derive(Clone)]
pub struct LanCert {
    cert: CertificateDer<'static>,
    key_pem: Vec<u8>,
    /// `remote.pair.start` `fingerprint`.
    pub fingerprint: String,
}

impl std::fmt::Debug for LanCert {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LanCert").field("fingerprint", &self.fingerprint).finish_non_exhaustive()
    }
}

fn fingerprint(der: &[u8]) -> String {
    let d: [u8; 32] = Sha256::digest(der).into();
    format_fingerprint(&d)
}

impl LanCert {
    /// The certificate in DER.
    pub fn der(&self) -> &[u8] {
        self.cert.as_ref()
    }

    /// Load the certificate, or create it when it is missing or unreadable.
    pub fn load_or_create(paths: &Paths) -> std::io::Result<LanCert> {
        match LanCert::load(paths) {
            Ok(c) => return Ok(c),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::error!(error = %e, "the LAN certificate is unreadable; creating a new one"),
        }
        LanCert::create(paths)
    }

    fn load(paths: &Paths) -> std::io::Result<LanCert> {
        let bad = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned());
        let cert_pem = ufs::read_limited(&paths.remote_cert_file(), 64 * 1024)?;
        let key_pem = ufs::read_limited(&paths.remote_key_file(), 64 * 1024)?;
        let cert =
            CertificateDer::from_pem_slice(&cert_pem).map_err(|_| bad("remote-cert.pem holds no certificate"))?;
        PrivateKeyDer::from_pem_slice(&key_pem).map_err(|_| bad("remote-key.pem holds no key"))?;
        let c = LanCert { fingerprint: fingerprint(cert.as_ref()), cert, key_pem };
        c.server_config().map_err(|e| bad(&format!("the certificate and key do not match: {e}")))?;
        Ok(c)
    }

    fn create(paths: &Paths) -> std::io::Result<LanCert> {
        let err = |e: rcgen::Error| std::io::Error::other(e.to_string());
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(err)?;
        let mut params = rcgen::CertificateParams::new(vec!["bathysphere".to_owned()]).map_err(err)?;
        let mut dn = rcgen::DistinguishedName::new();
        dn.push(rcgen::DnType::CommonName, "Bathysphere");
        params.distinguished_name = dn;
        let cert = params.self_signed(&key).map_err(err)?;
        let key_pem = key.serialize_pem().into_bytes();
        ufs::write_atomic(&paths.remote_key_file(), &key_pem, SECRET_FILE_MODE)?;
        ufs::write_atomic(&paths.remote_cert_file(), cert.pem().as_bytes(), SECRET_FILE_MODE)?;
        let der = cert.der().clone();
        tracing::info!("created the LAN certificate");
        Ok(LanCert { fingerprint: fingerprint(der.as_ref()), cert: der, key_pem })
    }

    /// A TLS 1.3-only server configuration with this certificate.
    pub fn server_config(&self) -> Result<Arc<rustls::ServerConfig>, rustls::Error> {
        let key = PrivateKeyDer::from_pem_slice(&self.key_pem).map_err(|e| rustls::Error::General(e.to_string()))?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut cfg = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(vec![self.cert.clone()], key)?;
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Arc::new(cfg))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn created_once_then_reused_with_the_same_fingerprint() {
        let d = tempfile::tempdir().unwrap();
        let paths = Paths::under(d.path());
        std::fs::create_dir_all(&paths.state_dir).unwrap();
        let a = LanCert::load_or_create(&paths).unwrap();
        assert!(bathys_proto::api::is_fingerprint(&a.fingerprint));
        for f in [paths.remote_cert_file(), paths.remote_key_file()] {
            assert_eq!(std::fs::metadata(&f).unwrap().mode() & 0o777, 0o600);
        }
        let b = LanCert::load_or_create(&paths).unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        b.server_config().unwrap();
        // A broken file is replaced (a new fingerprint).
        std::fs::write(paths.remote_key_file(), b"junk").unwrap();
        let c = LanCert::load_or_create(&paths).unwrap();
        assert_ne!(c.fingerprint, a.fingerprint);
    }
}
