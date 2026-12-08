//! Float semantics (Language Reference 6.5): strict IEEE 754 with one canonical NaN, and the display form —
//! shortest round-trip digits in plain notation with a fractional part (`NaN`, `Infinity`, `-Infinity`).

/// The canonical NaN: positive, quiet, zero payload (Rust's `f64::NAN` promises no bit pattern).
pub const NAN_BITS: u64 = 0x7FF8_0000_0000_0000;
pub const NAN32_BITS: u32 = 0x7FC0_0000;
pub const NAN: f64 = f64::from_bits(NAN_BITS);
pub const NAN32: f32 = f32::from_bits(NAN32_BITS);

/// Every NaN result is the canonical NaN. The test runs on the bits as integers: LLVM treats NaN payloads and
/// signs as interchangeable, so a floating-point `is_nan` branch returning a NaN constant may be folded away.
#[inline(never)]
pub fn canon(x: f64) -> f64 {
    let b = x.to_bits();
    let nan = (b & 0x7FF0_0000_0000_0000) == 0x7FF0_0000_0000_0000 && (b & 0x000F_FFFF_FFFF_FFFF) != 0;
    f64::from_bits(if nan { NAN_BITS } else { b })
}

#[inline(never)]
pub fn canon32(x: f32) -> f32 {
    let b = x.to_bits();
    let nan = (b & 0x7F80_0000) == 0x7F80_0000 && (b & 0x007F_FFFF) != 0;
    f32::from_bits(if nan { NAN32_BITS } else { b })
}

/// `a op b` for `+ - * /`, with IEEE division by zero.
pub fn f64_op(op: char, a: f64, b: f64) -> f64 {
    match op {
        '+' => canon(a + b),
        '-' => canon(a - b),
        '*' => canon(a * b),
        _ => {
            if b == 0.0 {
                if a == 0.0 || a.is_nan() {
                    return canon(f64::NAN);
                }
                return f64::INFINITY.copysign(a) * 1.0f64.copysign(b);
            }
            canon(a / b)
        }
    }
}

pub fn f32_op(op: char, a: f32, b: f32) -> f32 {
    canon32(f64_op(op, a as f64, b as f64) as f32)
}

pub fn sqrt(x: f64) -> f64 {
    canon(x.sqrt())
}

/// The `Float` a decimal number's text gives (a JSON number, an integer of any size included): the nearest binary64,
/// rounded once, a signed infinity past the largest (LR 6.5, 6.10; D-2132). None only for text that is no number.
/// The interpreter's `float(text)`.
pub fn of_text(text: &str) -> Option<f64> {
    text.parse::<f64>().ok().map(canon)
}

/// The `Float32` it gives: the nearest binary32, rounded once from the text, never through the binary64 nearest it,
/// whose own rounding can land on a binary32 tie the number is not on (`1.00000005960464477539062500001` is above the
/// tie between 1 and the next binary32; LR 6.5; D-2133). The interpreter's `F32.of_text`.
pub fn of_text32(text: &str) -> Option<f32> {
    text.parse::<f32>().ok().map(canon32)
}

/// LR 6.5 maths: total, canonical NaN, at most 4 ULP from the rounded reference
/// and 8 ULP between backends (X-1170). Shared by the VM and native lowering.
pub fn math(op: &str, x: f64, y: f64) -> f64 {
    canon(match op {
        "sin" => x.sin(),
        "cos" => x.cos(),
        "tan" => x.tan(),
        "asin" => x.asin(),
        "acos" => x.acos(),
        "atan" => x.atan(),
        "atan2" => x.atan2(y),
        "sinh" => x.sinh(),
        "cosh" => x.cosh(),
        "tanh" => x.tanh(),
        "exp" => x.exp(),
        "ln" => x.ln(),
        "log2" => x.log2(),
        "log10" => x.log10(),
        "pow" => x.powf(y),
        "hypot" => x.hypot(y),
        "cbrt" => x.cbrt(),
        _ => unreachable!("unknown maths intrinsic: {op}"),
    })
}

/// IEEE totalOrder as a signed key.
pub fn total_order(x: f64) -> i64 {
    let mut b = x.to_bits();
    if b >> 63 == 1 {
        b ^= 0x7FFF_FFFF_FFFF_FFFF;
    }
    b as i64
}

/// The shortest round-trip digits of a finite binary64 in `{:e}` notation (`-2.9802322387695312e-8`; LR 6.5, D-2003):
/// the fewest significant digits that read back as `x`; of those, the one nearest `x`; of two equally near, the one
/// whose last digit is even. This is what Python's `repr` (the interpreter) and ECMAScript's `Number#toString` write.
/// Rust's shortest formatting breaks an exact tie upwards (2^-25 = 2.98023223876953125e-8 is `…313` there), so its
/// digits are checked against the nearest decimal of the same length, which Rust's exact formatting rounds half to
/// even: that one is taken when it reads back as `x`. Float display and `Decimal.fromFloat` both use it.
pub fn shortest_e(x: f64) -> String {
    let s = format!("{x:e}");
    let n = s.split('e').next().unwrap_or("").bytes().filter(u8::is_ascii_digit).count();
    let r = format!("{:.*e}", n.saturating_sub(1), x);
    if r != s && r.parse::<f64>().is_ok_and(|y| y.to_bits() == x.to_bits()) {
        r
    } else {
        s
    }
}

/// `shortest_e` for a binary32: the fewest digits that read back as `x` as a binary32 (D-2003).
pub fn shortest_e32(x: f32) -> String {
    let s = format!("{x:e}");
    let n = s.split('e').next().unwrap_or("").bytes().filter(u8::is_ascii_digit).count();
    let r = format!("{:.*e}", n.saturating_sub(1), x);
    if r != s && r.parse::<f32>().is_ok_and(|y| y.to_bits() == x.to_bits()) {
        r
    } else {
        s
    }
}

/// `{:e}` digits in plain notation, with no exponent (`2.5e-3` is `0.0025`, `1e3` is `1000`), as Rust's `{}` and the
/// interpreter's `format(Decimal(repr(x)), "f")` write them.
fn plain(e: &str) -> String {
    let (mantissa, exponent) = e.split_once('e').unwrap_or((e, "0"));
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(m) => ("-", m),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let k: i64 = exponent.parse().unwrap_or(0);
    let body = if k >= 0 {
        let whole = (k + 1) as usize;
        if digits.len() <= whole {
            format!("{digits}{}", "0".repeat(whole - digits.len()))
        } else {
            format!("{}.{}", &digits[..whole], &digits[whole..])
        }
    } else {
        format!("0.{}{digits}", "0".repeat((-k - 1) as usize))
    };
    format!("{sign}{body}")
}

/// The display form of a binary64: its shortest round-trip digits in plain notation, with a fractional part.
pub fn display(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let mut s = plain(&shortest_e(x));
    if !s.contains('.') {
        s.push_str(".0");
    }
    s
}

/// The display form of a binary32.
pub fn display32(x: f32) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let mut s = plain(&shortest_e32(x));
    if !s.contains('.') {
        s.push_str(".0");
    }
    s
}

/// The shortest digits of `x` as Python's `repr` writes them (used where the interpreter parses `repr(x)`).
pub fn repr_digits(x: f64) -> String {
    shortest_e(x)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_matches_the_interpreter() {
        assert_eq!(display(1.0), "1.0");
        assert_eq!(display(0.1 + 0.2), "0.30000000000000004");
        assert_eq!(display(1e300), format!("1{}.0", "0".repeat(300)));
        assert_eq!(display(1e-7), "0.0000001");
        assert_eq!(display(-0.0), "-0.0");
        assert_eq!(display(f64::NAN), "NaN");
        assert_eq!(display(-f64::INFINITY), "-Infinity");
        assert_eq!(display32(0.1f32), "0.1");
        assert_eq!(display32(16777216.0f32), "16777216.0");
    }

    #[test]
    fn ieee_division_and_order() {
        assert!(f64_op('/', 0.0, 0.0).is_nan());
        assert_eq!(f64_op('/', 0.0, 0.0).to_bits(), 0x7FF8_0000_0000_0000);
        assert_eq!(sqrt(-1.0).to_bits(), 0x7FF8_0000_0000_0000);
        assert!(total_order(sqrt(-1.0)) > total_order(f64::INFINITY));
        assert_eq!(f64_op('/', 1.0, -0.0), f64::NEG_INFINITY);
        assert!(total_order(-1.0) < total_order(-0.0));
        assert!(total_order(-0.0) < total_order(0.0));
        assert!(total_order(1.0) < total_order(f64::INFINITY));
    }
}
