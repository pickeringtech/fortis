//! LR 6.5: free functions, labels and function values all reach the shared scalar runtime.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
#[test]
fn math_calls_lower_with_declared_argument_order() {
    let source = "import fortis.numeric.math as math\nfunc main() {\nlet f: pure fn(Float) Float = math.sin\ndiscard f(0.0)\ndiscard math.atan2(x: 2.0, y: 1.0)\ndiscard math.pow(2.0, 3.0)\n}\n";
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "math".into(),
        file: "math.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    let rs = fortis_lower::lower(&fixture::build(source), &options)
        .unwrap()
        .main_rs;
    for operation in ["sin", "atan2", "pow"] {
        assert!(
            rs.contains(&format!("rt::float::math(\"{operation}\"")),
            "{rs}"
        );
    }
}
