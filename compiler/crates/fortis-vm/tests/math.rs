//! LR 6.5: shared reference values and exceptional total-function cases.
use fortis_runtime::float::{total_order, NAN_BITS};
use fortis_testkit::Json;
use fortis_vm::{intrinsics, machine::Vm, value::Value};

fn check(input: &Json, expected: &Json) {
    let args: Vec<f64> = input
        .get("args")
        .unwrap()
        .as_arr()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().parse().unwrap())
        .collect();
    let program = fortis_mir::Program::default();
    let mut vm = Vm::new(&program, "math.ft");
    let Value::Float(actual) = intrinsics::call(
        &mut vm,
        input.get("op").unwrap().as_str().unwrap(),
        args.into_iter().map(Value::Float).collect(),
    )
    .unwrap() else {
        panic!("math result is not Float");
    };
    let target: f64 = expected
        .get("value")
        .unwrap()
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    if target.is_nan() {
        assert_eq!(actual.to_bits(), NAN_BITS);
    } else if target == 0.0 || target.is_infinite() {
        assert_eq!(actual.to_bits(), target.to_bits());
    } else {
        assert!(
            (total_order(actual) as i128 - total_order(target) as i128).abs()
                <= expected.get("ulp").unwrap().as_i64().unwrap() as i128,
            "{actual}"
        );
    }
}
fortis_testkit::case_tests!("runtime/math.json", check;
sin_finite,
cos_finite,
tan_finite,
asin_finite,
acos_finite,
atan_finite,
atan2_finite,
sinh_finite,
cosh_finite,
tanh_finite,
exp_finite,
ln_finite,
log2_finite,
log10_finite,
pow_finite,
hypot_finite,
cbrt_finite,
sin_nan,
cos_nan,
tan_nan,
asin_nan,
acos_nan,
atan_nan,
atan2_nan,
sinh_nan,
cosh_nan,
tanh_nan,
exp_nan,
ln_nan,
log2_nan,
log10_nan,
pow_nan,
hypot_nan,
cbrt_nan,
sin_negative_zero,
tan_negative_zero,
asin_negative_zero,
atan_negative_zero,
sinh_negative_zero,
tanh_negative_zero,
cbrt_negative_zero,
sin_infinity,
cos_infinity,
tan_infinity,
asin_domain,
acos_domain,
ln_domain,
ln_zero,
ln_infinity,
log2_domain,
log2_zero,
log2_infinity,
log10_domain,
log10_zero,
log10_infinity,
exp_overflow,
cosh_overflow,
sinh_overflow,
pow_negative_fraction,
pow_zero_pole,
pow_negative_zero_odd_pole,
pow_negative_zero_even_pole,
pow_negative_zero_odd,
pow_nan_zero,
pow_one_nan,
pow_minus_one_infinity,
pow_negative_infinity_fraction,
pow_overflow_odd,
pow_overflow_even,
pow_underflow,
hypot_infinity_nan,
hypot_nan_infinity,
hypot_negative_zero,
atan2_negative_zero,
atan2_negative_axis,
cbrt_negative,
cbrt_subnormal,
cbrt_exact_cube_negative,
cbrt_exact_cube,
cbrt_exact_cube_fraction,
cbrt_exact_cube_large
);
