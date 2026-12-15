//! The token verifiers' core (Platform 8.1, 8.2; v0.3 R19; X-926 to X-929) over the shared case table that
//! interpreter/auth.py also passes: tests/cases/auth/tokens.json (RFC 8032 and RFC 4231 vectors, and tokens OpenSSL
//! signed: valid, tampered, signed with another key, of another algorithm, expired, early, for another audience).
use fortis_runtime::auth::{bearer, check_key, claim, claim_scopes, claim_texts, same_key, verify, verify_issued, verify_signature, Claim, Key, MAX_TOKEN, TYPES};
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
        "issued" => {
            // the row's key set read as an issuer's, its keys selected by the token's header (X-1417)
            let (keys, _) = fortis_runtime::issuers::key_set(200, None, &s("keys")).map_err(|c| format!("the row's key set: {c}"))?;
            let algorithms: Vec<String> = input.get("algorithms").and_then(Json::as_arr).map(|a| a.iter().filter_map(Json::as_str).map(str::to_string).collect()).unwrap_or_default();
            let lookup = |kid: Option<&str>, alg: &str| fortis_runtime::issuers::select(&keys, kid, alg).map(|k| k.key(alg));
            let now = input.get("now").and_then(Json::as_i64).unwrap() as i128;
            match verify_issued(verify_signature, &s("token"), &lookup, &s("issuer"), &s("audience"), &algorithms, now, MAX_TOKEN, &TYPES, &[]) {
                Ok(p) => Json::obj([("ok", Json::str(&p))]),
                Err(c) => Json::obj([("fail", Json::str(c))]),
            }
        }
        "texts" => Json::Arr(claim_texts(&s("payload"), &s("claim")).iter().map(|t| Json::str(t)).collect()),
        "scopes" => Json::Arr(claim_scopes(&s("payload")).iter().map(|t| Json::str(t)).collect()),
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
