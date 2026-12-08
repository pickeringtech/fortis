//! What an HTTPS listener presents (Platform 2.3, 8.3; v0.3 Q10, X-942): `fortis.runtime`'s `Tls.load` reads a
//! certificate chain and its private key from two PEM files' bytes into a rustls server configuration (ring, TLS 1.2
//! and 1.3). The interpreter's peer is Python's `ssl` (`interpreter/intrinsics.py`'s `tls_load`). The key stays in
//! the host: a program's `Tls` value names a configuration this module keeps, never the key's bytes.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

/// The configuration a listener presents, for the backends to hold without naming rustls.
pub use rustls::ServerConfig;

/// Files that hold no certificate, no key, or a key that is not the certificate's.
pub const BAD_IDENTITY: &str = "http.bad_identity";

/// A server configuration presenting the chain in `certificate` (the server's certificate first) and the key in
/// `key` (PKCS #8, PKCS #1 or SEC1), or `http.bad_identity`.
pub fn identity(certificate: &[u8], key: &[u8]) -> Result<Arc<rustls::ServerConfig>, &'static str> {
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(certificate).collect::<Result<_, _>>().map_err(|_| BAD_IDENTITY)?;
    if chain.is_empty() {
        return Err(BAD_IDENTITY);
    }
    let key = PrivateKeyDer::from_pem_slice(key).map_err(|_| BAD_IDENTITY)?;
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| BAD_IDENTITY)?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(|_| BAD_IDENTITY)?;
    Ok(Arc::new(config))
}

fn kept() -> &'static Mutex<HashMap<u64, Arc<rustls::ServerConfig>>> {
    static K: OnceLock<Mutex<HashMap<u64, Arc<rustls::ServerConfig>>>> = OnceLock::new();
    K.get_or_init(Default::default)
}

/// Keeps a configuration for a value of the VM to name: its id.
pub fn keep(config: Arc<rustls::ServerConfig>) -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    kept().lock().unwrap_or_else(|e| e.into_inner()).insert(id, config);
    id
}

/// The configuration an id names.
pub fn kept_config(id: u64) -> Option<Arc<rustls::ServerConfig>> {
    kept().lock().unwrap_or_else(|e| e.into_inner()).get(&id).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/tls").join(name)).unwrap()
    }

    #[test]
    fn a_certificate_and_its_key_make_an_identity() {
        assert!(identity(&fixture("server.pem"), &fixture("server.key")).is_ok());
        assert!(identity(&fixture("untrusted.pem"), &fixture("untrusted.key")).is_ok());
    }

    #[test]
    fn a_missing_or_mismatched_part_is_a_bad_identity() {
        assert_eq!(identity(b"", &fixture("server.key")).err(), Some(BAD_IDENTITY));
        assert_eq!(identity(&fixture("server.pem"), b"no key").err(), Some(BAD_IDENTITY));
        assert_eq!(identity(&fixture("server.pem"), &fixture("untrusted.key")).err(), Some(BAD_IDENTITY));
        assert_eq!(identity(&fixture("server.key"), &fixture("server.pem")).err(), Some(BAD_IDENTITY));
    }
}
