//! Scalar defaults use Fortis arithmetic and literal spelling.
use fortis_testkit::Json;
fn check(input:&Json,expected:&Json){
 let source=input.get("source").unwrap().as_str().unwrap();
 let (models,p)=fortis_di::models::analyse(source);
 let actual=p.iter().map(|p|p.code).collect::<Vec<_>>();
 let wanted=expected.get("codes").unwrap().as_arr().unwrap().iter().map(|v|v.as_str().unwrap()).collect::<Vec<_>>();
 assert_eq!(actual,wanted,"{source}\n{p:?}");
 if p.is_empty(){assert_eq!(fortis_di::models::sql_default(&models[0].columns[1]).as_deref(),expected.get("sql_default").and_then(Json::as_str),"{source}");}
}
fortis_testkit::case_tests!("data/defaults.json", check;
    large_integer_division,
    negative_division,
    negative_dividend_remainder,
    negative_divisor_remainder,
    negative_float_remainder,
    nul_unicode_string,
    literal_unicode_escape,
    raw_backslash,
    escaped_interpolation,
    quoted_string,
    float_exponent,
    float_negative_exponent,
    float_infinity,
    float_negative_infinity,
    float_nan_refused,
    boolean_arithmetic_refused,
    string_multiplication_refused,
    nullable_default,
    formfeed_backspace,
    leading_zero_integer,
    radix_integer_arithmetic
);
