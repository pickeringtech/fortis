//! LR 3.2, 14 (X-858): the formatter prints `expect value matches snapshot "name"` canonically, keeps the tree, and
//! is idempotent.
use fortis_testkit::Json;
fn shape(s: &str) -> String {
    let p = fortis_syntax::parse_module(s).unwrap();
    fortis_fmt::shape(&p.root, &p.toks)
}
fn check(d: &Json, e: &Json) {
    let src = d.as_str().unwrap();
    let out = fortis_fmt::format(src).unwrap();
    assert_eq!(out, e.as_str().unwrap());
    assert_eq!(shape(src), shape(&out));
    assert_eq!(fortis_fmt::format(&out).unwrap(), out);
}
fortis_testkit::case_tests!("formatting/snapshots.json", check; spacing, block);
