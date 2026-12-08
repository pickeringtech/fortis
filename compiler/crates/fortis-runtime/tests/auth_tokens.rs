//! The token verifiers' core (Platform 8.1, 8.2; v0.3 R19; X-926 to X-929) over the shared case table that
//! interpreter/auth.py also passes: tests/cases/auth/tokens.json (RFC 8032 and RFC 4231 vectors, and tokens OpenSSL
//! signed: valid, tampered, signed with another key, of another algorithm, expired, early, for another audience).
use fortis_runtime::auth::{bearer, check_key, claim, same_key, verify, verify_signature, Claim, Key};
use fortis_testkit::Json;

fn hex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn opt(j: &Json, k: &str) -> Option<String> {
    j.get(k).and_then(Json::as_str).map(str::to_string)
}

fn check(input: &Json, expect: &Json) -> Result<(), String> {
    let s = |k: &str| input.get(k).and_then(Json::as_str).unwrap_or_default().to_string();
    let got = match s("op").as_str() {
        "token" => {
            let now = input.get("now").and_then(Json::as_i64).unwrap() as i128;
            match verify(&s("token"), &s("algorithm"), &s("key"), opt(input, "issuer").as_deref(), opt(input, "audience").as_deref(), now) {
                Ok(p) => Json::obj([("ok", Json::str(&p))]),
                Err(c) => Json::obj([("fail", Json::str(c))]),
            }
        }
        "key" => check_key(&s("algorithm"), &s("key")).map_or(Json::Null, Json::str),
        "signature" => {
            let alg = s("algorithm");
            let raw = hex(&s("key"));
            let key = match alg.as_str() {
                "HS256" => Key::Hmac("HS256", raw),
                "HS384" => Key::Hmac("HS384", raw),
                "HS512" => Key::Hmac("HS512", raw),
                "EdDSA" => Key::Ed25519(raw),
                other => return Err(format!("no primitive rows for {other}")),
            };
            Json::Bool(verify_signature(&key, &hex(&s("message")), &hex(&s("signature"))))
        }
        "claim" => match claim(&s("payload"), &s("claim"), &s("kind")) {
            None => Json::Null,
            Some(Claim::Text(t)) => Json::str(&t),
            Some(Claim::Integer(n)) => Json::Int(n),
            Some(Claim::Flag(b)) => Json::Bool(b),
        },
        "bearer" => bearer(opt(input, "header").as_deref()).map_or(Json::Null, Json::str),
        "same" => Json::Bool(same_key(&s("presented"), &s("key"))),
        other => return Err(format!("unknown op {other}")),
    };
    if &got == expect {
        Ok(())
    } else {
        Err(format!("got {}, expected {}", got.to_line(), expect.to_line()))
    }
}

#[test]
fn every_row_of_the_shared_table() {
    let rows = fortis_testkit::read_cases("auth/tokens.json");
    let failures: Vec<String> = rows.iter().filter_map(|r| check(&r.input, &r.expect).err().map(|e| format!("{}: {e}", r.name))).collect();
    assert!(failures.is_empty(), "{} of {} rows differ:\n{}", failures.len(), rows.len(), failures.join("\n"));
}
