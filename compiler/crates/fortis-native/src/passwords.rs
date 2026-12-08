//! Secret boundary for password hashing; never exports password text.
use crate::host::Secret;
pub fn hash(password: &Secret<String>) -> String {
    fortis_runtime::passwords::hash(password.expose()).unwrap_or_else(crate::dynamic_t)
}
pub fn matches(hash: &str, password: &Secret<String>) -> bool {
    fortis_runtime::passwords::matches(hash, password.expose())
}
pub fn dummy_match(password: &Secret<String>) -> bool {
    fortis_runtime::passwords::dummy_match(password.expose())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn password_vectors_and_native_hash() {
        for row in fortis_testkit::read_cases("security/passwords.json") {
            let encoded = row.input.get("hash").unwrap().as_str().unwrap();
            let password = Secret::configured(row.input.get("password").unwrap().as_str().unwrap().to_string());
            assert_eq!(fortis_testkit::Json::Bool(matches(encoded, &password)), row.expect, "{}", row.name);
        }
        let encoded = hash(&Secret::configured("correct horse 🐴".into()));
        assert!(matches(&encoded, &Secret::configured("correct horse 🐴".into())));
        if std::env::var_os("FORTIS_PASSWORD_VECTOR").is_some() { println!("native-vector:{encoded}"); }
    }
}
