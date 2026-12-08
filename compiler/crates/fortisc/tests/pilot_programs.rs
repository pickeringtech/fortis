//! D-2323: the small programs of the documentation pilot, each of which once showed a defect, on the production checker,
//! the VM and native code (tests/cases/pilot/programs.json, shared with the reference's
//! tests/python/documentation/test_pilot_programs.py). The release's safety review names them as what keeps those
//! defects fixed.
use fortis_testkit::{process, Json};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

fn fortisc(args: &[&str]) -> (Option<i32>, String) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let out = process::output_within(Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root).args(args), Duration::from_secs(600));
    (out.status.code(), format!("{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

/// What the `observed:` line of `fortisc vm` or `fortisc native` gives.
fn observed(text: &str) -> Option<&str> {
    text.lines().find_map(|l| l.strip_prefix("observed: "))
}

fn check(input: &Json, expect: &Json) {
    let path = input.get("path").unwrap().as_str().unwrap();
    let (status, text) = fortisc(&["check", "--format", "json", path]);
    let records: Vec<Json> = text.lines().filter(|l| l.starts_with('{')).map(|l| Json::parse(l).unwrap())
        .map(|r| Json::Arr(["code", "severity", "line"].iter().map(|k| r.get(k).unwrap().clone()).collect())).collect();
    if let Some(want) = expect.get("records") {
        assert_eq!(&Json::Arr(records), want);
        return;
    }
    assert!(status == Some(0) && records.is_empty(), "check: exit {status:?}: {text}");
    if let Some(want) = expect.get("observed") {
        for backend in ["vm", "native"] {
            let (_, text) = fortisc(&[backend, path]);
            assert_eq!(observed(&text), want.as_str(), "{backend}: {text}");
        }
        return;
    }
    let Json::Int(passed) = expect.get("passed").unwrap() else { panic!("{expect:?}") };
    let (status, text) = fortisc(&["test", "--format", "json", path]);
    assert!(status == Some(0) && text.contains(&format!("\"failed\": 0, \"kind\": \"test-summary\", \"passed\": {passed},")), "vm: exit {status:?}: {text}");
    let (status, text) = fortisc(&["native", "--tests", path]);
    assert_eq!((status, observed(&text)), (Some(0), Some(format!("{passed} passed, 0 failed").as_str())), "native: {text}");
}

fortis_testkit::case_tests!("pilot/programs.json", check;
    catch_in_loop, copy_imported_optional, failure_origin, generic_bound_annotated_local, guide_derive_comparable,
    handwritten_displayable, if_expression_narrowing, listview_inference, move_in_returning_branch,
    narrowed_optional_loan_copy, narrowing_in_or, native_const_argument, native_enum_payload, native_narrowed_loans,
    native_narrowed_local_move, recovers_main, recovers_through_lambda, string_refinement_validate,
    unimported_member_type, unused_import
);
