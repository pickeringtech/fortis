//! The fixed v0.4 password format (Platform 8.2; X-1010).
#![forbid(unsafe_code)]
use crate::json::{base64url_decode, base64url_encode};
use ring::{rand::{SecureRandom, SystemRandom}, hmac};

const PREFIX: &str = "$scrypt$ln=17,r=8,p=1$";
fn encode(raw: &[u8]) -> String { base64url_encode(raw).replace('-', "+").replace('_', "/") }
fn decode(text: &str) -> Option<Vec<u8>> {
    if !text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/') { return None; }
    base64url_decode(&text.replace('+', "-").replace('/', "_"))
}
fn parse(text: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    if text.len() != PREFIX.len() + 66 { return None; }
    let (salt, hash) = text.strip_prefix(PREFIX)?.split_once('$')?;
    if salt.len() != 22 || hash.len() != 43 { return None; }
    Some((decode(salt)?, decode(hash)?))
}
fn derive(password: &str, salt: &[u8]) -> [u8; 32] {
    let mut result = [0; 32];
    let params = scrypt::Params::new(17, 8, 1).expect("fixed scrypt parameters");
    scrypt::scrypt(password.as_bytes(), salt, &params, &mut result).expect("fixed scrypt output length");
    result
}
pub fn hash(password: &str) -> Result<String, &'static str> {
    let mut salt = [0; 16];
    SystemRandom::new().fill(&mut salt).map_err(|_| "password random source unavailable")?;
    Ok(format!("{PREFIX}{}${}", encode(&salt), encode(&derive(password, &salt))))
}
pub fn matches(text: &str, password: &str) -> bool {
    let Some((salt, expected)) = parse(text) else { return false; };
    // ring's HMAC verification provides a maintained constant-time equality operation.
    let key = hmac::Key::new(hmac::HMAC_SHA256, &expected);
    let tag = hmac::sign(&key, b"fortis.password.compare");
    let actual = hmac::Key::new(hmac::HMAC_SHA256, &derive(password, &salt));
    hmac::verify(&actual, b"fortis.password.compare", tag.as_ref()).is_ok()
}
pub fn dummy_match(password: &str) -> bool {
    std::hint::black_box(derive(password, &[0; 16]));
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_refused() {
        for text in ["", "$scrypt$ln=99,r=8,p=1$a$b", "$scrypt$ln=17,r=8,p=1$a$b"] {
            assert!(!matches(text, "p"));
        }
    }
    #[test]
    fn random_salts_round_trip() {
        let a = hash("p").unwrap(); let b = hash("p").unwrap();
        assert_ne!(a, b); assert!(matches(&a, "p"));
    }
}
