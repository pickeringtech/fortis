//! The token verifiers' signatures on `ring` (v0.3 R19; X-926): the one file both fortis-runtime (with its `tokens`
//! feature, which native code has through `http`) and fortis-vm (which names `ring` itself) compile, so that the
//! native runtime's crate graph never reaches ring unless a program imports `fortis.http` (X-930), however the
//! workspace's features unify.

use super::auth::Key;

/// Whether `sig` is `key`'s signature of `message`.
pub fn verify_signature(key: &Key, message: &[u8], sig: &[u8]) -> bool {
    use ring::{hmac, signature};
    match key {
        Key::Hmac(alg, raw) => {
            let a = match *alg {
                "HS256" => hmac::HMAC_SHA256,
                "HS384" => hmac::HMAC_SHA384,
                _ => hmac::HMAC_SHA512,
            };
            hmac::verify(&hmac::Key::new(a, raw), message, sig).is_ok()
        }
        Key::Rsa { n, e, pss } => {
            let params = if *pss { &signature::RSA_PSS_2048_8192_SHA256 } else { &signature::RSA_PKCS1_2048_8192_SHA256 };
            signature::RsaPublicKeyComponents { n: n.as_slice(), e: e.as_slice() }.verify(params, message, sig).is_ok()
        }
        Key::Ec(point) => signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, point).verify(message, sig).is_ok(),
        Key::Ed25519(public) => signature::UnparsedPublicKey::new(&signature::ED25519, public).verify(message, sig).is_ok(),
    }
}
