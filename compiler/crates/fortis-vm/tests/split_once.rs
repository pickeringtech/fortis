//! X-783: both intrinsic receivers share first-split semantics.
use fortis_testkit::Json;
use fortis_mir::model::Program;
use fortis_vm::{intrinsics, machine::Vm, value::Value};
fn check(data: &Json, expect: &Json) {
    for owner in ["String", "StringView"] {
        let prog = Program::default();
        let mut vm = Vm::new(&prog, "unit");
        let args = ["text", "delimiter"].iter().map(|key| Value::str(data.get(key).unwrap().as_str().unwrap())).collect();
        let value = intrinsics::call(&mut vm, &format!("{owner}.splitOnce"), args).unwrap();
        let actual = match value {
            Value::Null => Json::Null,
            Value::Tuple(items) => Json::Arr(items.iter().map(|v| match v { Value::Str(s) => Json::str(&**s), _ => panic!("{v:?}") }).collect()),
            v => panic!("{v:?}"),
        };
        assert_eq!(&actual, expect);
    }
}
fortis_testkit::case_tests!("text/split_once.json", check; first, missing, empty, empty_both, empty_delimiter, start, end, unicode, overlap, nul);
