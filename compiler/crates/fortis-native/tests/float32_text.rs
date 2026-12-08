//! LR 6.10 (D-2059): a `Float32`'s canonical text is the shortest digits that read back to the same binary32, as it
//! displays (D-2003), not the digits of the binary64 it widens to; non-finite values stay strings. The VM writes it
//! with the same `fortis_runtime::float::display32`, and the interpreter's `codec.float32_text` is tested in
//! tests/python/evaluation/test_v08p5_runtime_fixes.py.
use fortis_native::codec::Codec;

fn text(x: f32) -> String {
    let mut out = String::new();
    x.enc_text(&mut out);
    out
}

#[test]
fn a_float32_text_is_its_own_shortest_digits() {
    assert_eq!(text(0.1), "0.1");
    assert_eq!(text(0.00024414062), "0.00024414062");
    assert_eq!(text(16777216.0), "16777216.0");
    assert_eq!(text(-0.0), "-0.0");
    assert_eq!(text(3.3), "3.3");
    assert_eq!(text(f32::MIN_POSITIVE), "0.000000000000000000000000000000000000011754944");
    assert_eq!(text(f32::NAN), "\"NaN\"");
    assert_eq!(text(f32::INFINITY), "\"Infinity\"");
    assert_eq!(text(f32::NEG_INFINITY), "\"-Infinity\"");
    // a binary64 keeps its own digits
    let mut out = String::new();
    0.1f64.enc_text(&mut out);
    assert_eq!(out, "0.1");
}

/// Every text reads back to the same binary32 (seeded: a fixed walk over bit patterns).
#[test]
fn a_float32_text_reads_back() {
    let mut bits: u32 = 0x3dcc_cccd;
    for _ in 0..20_000 {
        bits = bits.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let x = f32::from_bits(bits);
        if !x.is_finite() {
            continue;
        }
        let t = text(x);
        assert_eq!(t.parse::<f32>().unwrap().to_bits(), x.to_bits(), "{t}");
    }
}
