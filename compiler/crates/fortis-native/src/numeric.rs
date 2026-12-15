//! Numeric intrinsics (6.4, 6.5, 15): checked integer operations with their failures, Duration and Timestamp.

use fortis_runtime::{DecError, Decimal, Rounding};

use crate::failure::{Dyn, Failure, Outcome};
use crate::show::Show;

fn overflow(op: &str) -> Failure {
    Failure::new("numeric.overflow", "").with("operation", Dyn::Str(op.to_string()))
}

#[inline]
pub fn int_add(a: i64, b: i64) -> Outcome<i64> {
    a.checked_add(b).ok_or_else(|| overflow("add"))
}
#[inline]
pub fn int_sub(a: i64, b: i64) -> Outcome<i64> {
    a.checked_sub(b).ok_or_else(|| overflow("sub"))
}
#[inline]
pub fn int_mul(a: i64, b: i64) -> Outcome<i64> {
    a.checked_mul(b).ok_or_else(|| overflow("mul"))
}
#[inline]
pub fn int_div(a: i64, b: i64) -> Outcome<i64> {
    if b == 0 {
        return Err(Failure::new("numeric.divide_by_zero", ""));
    }
    a.checked_div(b).ok_or_else(|| overflow("div"))
}
#[inline]
pub fn int_rem(a: i64, b: i64) -> Outcome<i64> {
    if b == 0 {
        return Err(Failure::new("numeric.divide_by_zero", ""));
    }
    Ok(a.wrapping_rem(b))
}
#[inline]
pub fn int_shift_left(a: i64, bits: i64) -> Outcome<i64> {
    if !(0..64).contains(&bits) {
        return Err(Failure::new("numeric.shift_range", "").with("bits", Dyn::Int(bits as i128)));
    }
    let r = (a as i128) << bits;
    if r < i64::MIN as i128 || r > i64::MAX as i128 {
        return Err(overflow("shiftLeft"));
    }
    Ok(r as i64)
}

#[inline]
pub fn int_shift_right(a: i64, bits: i64) -> Outcome<i64> {
    if !(0..64).contains(&bits) {
        return Err(Failure::new("numeric.shift_range", "").with("bits", Dyn::Int(bits as i128)));
    }
    Ok(a >> bits)
}

/// The checked, wrapping and saturating families of one integer type (6.4; X-1377), over its own Rust integer type:
/// the same results and failures as `Int`'s, at that type's bounds. The table generating their declarations is
/// conformance/tools/integer_families.py.
macro_rules! integer_family {
    ($module:ident, $t:ty, $width:expr, signed) => {
        integer_family!($module, $t, $width, {
            /// the absolute value (X-1378); MIN's is past the bounds
            #[inline]
            pub fn abs(a: $t) -> Outcome<$t> {
                a.checked_abs().ok_or_else(|| overflow("abs"))
            }
        });
    };
    ($module:ident, $t:ty, $width:expr, unsigned) => {
        integer_family!($module, $t, $width, {});
    };
    ($module:ident, $t:ty, $width:expr, { $($extra:item)* }) => {
        pub mod $module {
            use super::{overflow, Dyn, Failure, Outcome};
            $($extra)*

            /// the lesser, the greater and the clamped value (X-1378): total; `clamp`'s bounds are proved ordered by the
            /// checker, and it is the nearer bound otherwise, as on the interpreter and the VM (never a panic)
            #[inline]
            pub fn min(a: $t, b: $t) -> $t {
                a.min(b)
            }
            #[inline]
            pub fn max(a: $t, b: $t) -> $t {
                a.max(b)
            }
            #[inline]
            pub fn clamp(value: $t, low: $t, high: $t) -> $t {
                value.max(low).min(high)
            }
            /// base to the power exponent (X-1378): the refined exponent rules out a negative one; past `u32` only a
            /// base of 0, 1 or -1 stays within the bounds
            #[inline]
            pub fn pow(base: $t, exponent: i64) -> Outcome<$t> {
                if exponent < 0 {
                    return Err(overflow("pow"));
                }
                match u32::try_from(exponent) {
                    Ok(e) => base.checked_pow(e).ok_or_else(|| overflow("pow")),
                    Err(_) => match base as i128 {
                        0 => Ok(base),
                        1 => Ok(base),
                        -1 => Ok(if exponent % 2 == 0 { base.wrapping_mul(base) } else { base }),
                        _ => Err(overflow("pow")),
                    },
                }
            }

            fn shift_range(bits: $t) -> Failure {
                Failure::new("numeric.shift_range", "").with("bits", Dyn::Int(bits as i128))
            }
            #[inline]
            pub fn add(a: $t, b: $t) -> Outcome<$t> {
                a.checked_add(b).ok_or_else(|| overflow("add"))
            }
            #[inline]
            pub fn sub(a: $t, b: $t) -> Outcome<$t> {
                a.checked_sub(b).ok_or_else(|| overflow("sub"))
            }
            #[inline]
            pub fn mul(a: $t, b: $t) -> Outcome<$t> {
                a.checked_mul(b).ok_or_else(|| overflow("mul"))
            }
            #[inline]
            pub fn div(a: $t, b: $t) -> Outcome<$t> {
                if b == 0 {
                    return Err(Failure::new("numeric.divide_by_zero", ""));
                }
                a.checked_div(b).ok_or_else(|| overflow("div"))
            }
            #[inline]
            pub fn rem(a: $t, b: $t) -> Outcome<$t> {
                if b == 0 {
                    return Err(Failure::new("numeric.divide_by_zero", ""));
                }
                Ok(a.wrapping_rem(b))
            }
            /// a * 2^bits: in range exactly when a lies within MIN >> bits ..= MAX >> bits, the floors of the bounds
            /// over 2^bits, since each bound is a power of two or one less
            #[inline]
            pub fn shift_left(a: $t, bits: $t) -> Outcome<$t> {
                if !(0..$width).contains(&(bits as i128)) {
                    return Err(shift_range(bits));
                }
                if a > (<$t>::MAX >> bits) || a < (<$t>::MIN >> bits) {
                    return Err(overflow("shiftLeft"));
                }
                Ok(a << bits)
            }
            /// the floor of a / 2^bits: arithmetic on a signed type, logical on an unsigned one
            #[inline]
            pub fn shift_right(a: $t, bits: $t) -> Outcome<$t> {
                if !(0..$width).contains(&(bits as i128)) {
                    return Err(shift_range(bits));
                }
                Ok(a >> bits)
            }
            #[inline]
            pub fn wrapping_add(a: $t, b: $t) -> $t {
                a.wrapping_add(b)
            }
            #[inline]
            pub fn wrapping_sub(a: $t, b: $t) -> $t {
                a.wrapping_sub(b)
            }
            #[inline]
            pub fn wrapping_mul(a: $t, b: $t) -> $t {
                a.wrapping_mul(b)
            }
            #[inline]
            pub fn saturating_add(a: $t, b: $t) -> $t {
                a.saturating_add(b)
            }
            #[inline]
            pub fn saturating_sub(a: $t, b: $t) -> $t {
                a.saturating_sub(b)
            }
            #[inline]
            pub fn saturating_mul(a: $t, b: $t) -> $t {
                a.saturating_mul(b)
            }
        }
    };
}
integer_family!(int, i64, 64, signed);
integer_family!(int8, i8, 8, signed);
integer_family!(int16, i16, 16, signed);
integer_family!(int32, i32, 32, signed);
integer_family!(int64, i64, 64, signed);
integer_family!(uint8, u8, 8, unsigned);
integer_family!(uint16, u16, 16, unsigned);
integer_family!(uint32, u32, 32, unsigned);
integer_family!(uint64, u64, 64, unsigned);
integer_family!(uint, u64, 64, unsigned);

#[inline]
pub fn dec(r: Result<Decimal, DecError>, op: &str) -> Outcome<Decimal> {
    r.map_err(|e| {
        let f = Failure::new(e.code(), "");
        if e == DecError::Overflow {
            f.with("operation", Dyn::Str(op.to_string()))
        } else {
            f
        }
    })
}

#[inline]
pub fn rounding(variant: &str) -> Rounding {
    Rounding::from_name(variant).unwrap_or(Rounding::HalfEven)
}

/// `Duration` (6.2): nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Duration(pub i64);

impl Show for Duration {
    fn show(&self) -> String {
        fortis_runtime::time::display_duration(self.0)
    }
}

fn dur(ns: i128) -> Outcome<Duration> {
    if ns < i64::MIN as i128 || ns > i64::MAX as i128 {
        Err(overflow("duration"))
    } else {
        Ok(Duration(ns as i64))
    }
}

impl Duration {
    #[inline]
    pub fn of(n: i64, unit_ns: i64) -> Outcome<Duration> {
        dur(n as i128 * unit_ns as i128)
    }
    /// `Duration.days` and the other unit constructors: `n` units, saturating at the largest `Duration` (the smallest
    /// below it), as the interpreter and the VM do (15; the owner's decision of 10 December 2026, review Q8; D-1684).
    #[inline]
    pub fn saturating(n: i64, unit_ns: i64) -> Duration {
        Duration((n as i128 * unit_ns as i128).clamp(i64::MIN as i128, i64::MAX as i128) as i64)
    }
    #[inline]
    pub fn add(a: Duration, b: Duration) -> Outcome<Duration> {
        dur(a.0 as i128 + b.0 as i128)
    }
    #[inline]
    pub fn sub(a: Duration, b: Duration) -> Outcome<Duration> {
        dur(a.0 as i128 - b.0 as i128)
    }
    #[inline]
    pub fn multiply(a: Duration, k: i64) -> Outcome<Duration> {
        dur(a.0 as i128 * k as i128)
    }
    #[inline]
    pub fn nanoseconds(&self) -> i64 {
        self.0
    }
}

/// Unary `-` (LR 15) is total: negating the minimum count is a defect on every backend, as the unit constructors'
/// overflow is (10.8; D-1687).
impl std::ops::Neg for Duration {
    type Output = Duration;
    #[inline]
    fn neg(self) -> Duration {
        match self.0.checked_neg() {
            Some(n) => Duration(n),
            None => crate::defect("numeric.overflow"),
        }
    }
}

/// `Timestamp` (15): nanoseconds since the Unix epoch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Timestamp(pub i64);

impl Show for Timestamp {
    fn show(&self) -> String {
        fortis_runtime::time::display_timestamp(self.0)
    }
}

impl Timestamp {
    #[inline]
    pub fn add(t: Timestamp, d: Duration) -> Outcome<Timestamp> {
        let r = t.0 as i128 + d.0 as i128;
        if r < i64::MIN as i128 || r > i64::MAX as i128 {
            Err(overflow("Timestamp.add"))
        } else {
            Ok(Timestamp(r as i64))
        }
    }
}

/// `T.validate(x)` against a refinement: the value, or `refinement.out_of_range`.
#[inline]
pub fn validate(n: i128, lo: Option<i128>, hi: Option<i128>, origin: &'static str) -> Outcome<()> {
    if lo.map_or(false, |l| n < l) || hi.map_or(false, |h| n > h) {
        let b = |x: Option<i128>| x.map_or(Dyn::Null, Dyn::Int);
        return Err(Failure::new("refinement.out_of_range", origin).with("value", Dyn::Int(n)).with("low", b(lo)).with("high", b(hi)));
    }
    Ok(())
}
