//! v0.8 review round 2 (stream R9): native code's `Decimal` codec. 6.10 (D-1686): the binary codec reads back every
//! coefficient it writes, up to 2^96 - 1 in 14 LEB128 groups. 6.13 (D-1689): the text codec reads only the canonical
//! text `as Decimal` reads, for every `Decimal` row of tests/cases/runtime/numeric_text.json, which the interpreter's
//! and the VM's tests read too.
use fortis_native::codec::{from_bytes, from_text, to_bytes, Refine};
use fortis_native::Decimal;
use fortis_testkit::Json;

#[test]
fn every_coefficient_round_trips_in_binary() {
    let max = fortis_runtime::decimal::MAX_COEFF;
    for (coeff, scale) in [(0u128, 0u32), (1, 0), ((1 << 77) - 1, 0), (1 << 77, 0), (1 << 90, 5), (max, 0), (max, 28), (3333333333333333333333333333, 28)] {
        for neg in [false, true] {
            let d = Decimal::new(neg, coeff, scale).unwrap();
            let back: Decimal = from_bytes(&to_bytes(&d), &Refine::NONE, "t").unwrap();
            assert!(back == d && back.scale == scale, "{d}");
        }
    }
    let third = Decimal::new(false, 1, 0).unwrap().div(&Decimal::new(false, 3, 0).unwrap()).unwrap();
    let back: Decimal = from_bytes(&to_bytes(&third), &Refine::NONE, "t").unwrap();
    assert_eq!(back.to_string(), "0.3333333333333333333333333333");
}

#[test]
fn a_coefficient_past_96_bits_or_14_groups_is_invalid() {
    let header = |body: &[u8]| [b"FTB\x01".as_slice(), &[0x05, 0, 0], body].concat();
    let mut over = vec![];
    fortis_native::codec::varint(&mut over, fortis_runtime::decimal::MAX_COEFF + 1);
    let fifteen: Vec<u8> = [0x80u8; 14].iter().copied().chain([0x01]).collect();
    for body in [over, fifteen] {
        let got = from_bytes::<Decimal>(&header(&body), &Refine::NONE, "t");
        assert_eq!(got.err().map(|f| f.code), Some("codec.invalid"));
    }
}

#[test]
fn decimal_text_reads_the_canonical_grammar_only() {
    let mut failed = Vec::new();
    for row in fortis_testkit::read_cases("runtime/numeric_text.json") {
        if row.input.get("target").and_then(Json::as_str) != Some("Decimal") {
            continue;
        }
        let text = row.input.get("value").and_then(Json::as_str).unwrap();
        let mut json = String::new();
        fortis_native::codec::json_string(text, &mut json);
        let got = match from_text::<Decimal>(&json, &Refine::NONE, "t") {
            Ok(d) => d.to_string(),
            Err(f) => f.code.to_string(),
        };
        let want = row.expect.as_str().map_or("codec.invalid".to_string(), str::to_string);
        if got != want {
            failed.push(format!("{}: {got}, expected {want}", row.name));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
