#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_diag::Json;
use fortis_vm::{
    coverage::Coverage,
    testing::{self, Options},
};
fn check(input: &Json, expect: &Json) {
    let src = input.get("source").unwrap().as_str().unwrap();
    let prog = fixture::build(src);
    let mut coverage = Coverage::default();
    coverage
        .add_source("main", "unit", "unit.ft", src, &prog)
        .unwrap();
    let mut args: Vec<_> = input
        .get("options")
        .unwrap()
        .as_arr()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect();
    let temp = std::env::temp_dir().join(format!(
        "fortis-coverage-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    args.extend(["--corpus".into(), temp.to_string_lossy().into_owned()]);
    let protocol =
        fortis_runtime::testing::Options::parse(&args, "fortisc test unit.ft".into(), "vm")
            .unwrap();
    let mut opts = Options::from_protocol(protocol, Default::default());
    opts.test_coverage = Some(coverage.clone());
    let out = testing::run(&prog, "unit.ft", &opts);
    let _ = std::fs::remove_dir_all(&temp);
    assert_eq!(out.failed, 0, "{:?}", out.records);
    let records = coverage.records();
    let r = &records[0];
    let list = |key: &str| r.get(key).unwrap().as_arr().unwrap();
    let lines = Json::Arr(
        list("line_hits")
            .iter()
            .map(|x| x.get("line").unwrap().clone())
            .collect(),
    );
    let hits = Json::Arr(
        list("line_hits")
            .iter()
            .filter(|x| x.get("hit").unwrap().as_bool() == Some(true))
            .map(|x| x.get("line").unwrap().clone())
            .collect(),
    );
    let tuples = |key: &str, fields: &[&str]| {
        Json::Arr(
            list(key)
                .iter()
                .map(|x| Json::Arr(fields.iter().map(|k| x.get(k).unwrap().clone()).collect()))
                .collect(),
        )
    };
    assert_eq!(&lines, expect.get("lines").unwrap());
    assert_eq!(&hits, expect.get("hits").unwrap());
    assert_eq!(
        &tuples("branch_hits", &["line", "column", "kind", "outcome", "hit"]),
        expect.get("branches").unwrap()
    );
    assert_eq!(
        &tuples("failure_hits", &["function", "failure", "hit"]),
        expect.get("failures").unwrap()
    );
    for r in &records {
        assert!(fortis_diag::validate_coverage(r).is_empty());
    }
    assert!(coverage.lcov().contains("SF:unit.ft\n"));
}
fortis_testkit::case_tests!("testing/coverage.json", check;
    if_without_else, property_reaches_both, uncalled_and_examples, coalesce,
    written_failures, inferred_failure_excluded, match_guard, same_line_branches, empty_program,
    catch_and_handled_failure, catch_not_run, propagated_failure, recover_both_outcomes, optional_fail, match_alternatives_one_arm, if_expression, else_if, method_failure, multiline_expression, test_selection, boolean_and_loop_excluded, async_failure,
    constant_read_from_test, default_argument, class_default, uncalled_default, test_lambda_excluded, interpolated_branch, fuzz_reaches_both, mixin_failure, repeated_interpolated_branches, const_declaration_is_not_a_line, match_arm_line_needs_its_body
);
#[test]
fn disabled_has_no_recording_calls() {
    let prog = fixture::build("func f() Int { return 1 }\ntest \"f\" { expect f() == 1 }");
    fortis_vm::coverage::reset_calls();
    let out = testing::run(&prog, "unit.ft", &Options::default());
    assert_eq!(out.failed, 0);
    assert_eq!(out.coverage_calls, 0);
}

#[test]
fn package_source_identities_are_module_keys() {
    std::thread::Builder::new()
        .stack_size(64 * 1024 * 1024)
        .spawn(|| {
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
            let dir = root.join("conformance/testing/acme.coverage");
            let lib = fortis_mir::build::LibIndex::load(&root);
            let prog = fortis_mir::build_package(&dir, dir.parent().unwrap(), &lib).unwrap();
            let mut coverage = Coverage::default();
            let ps = fortis_names::resolve::PackageSet::load(&dir, dir.parent().unwrap()).unwrap();
            let index = ps
                .packages
                .iter()
                .position(|(_, p)| p.name == "acme.coverage")
                .unwrap();
            let imports = fortis_vm::coverage::module_imports(&ps, index);
            assert_eq!(
                imports.get("acme.coverage").map(String::as_str),
                Some("acme.coverage.stock")
            );
            for module in ["app", "stock"] {
                let source = std::fs::read_to_string(dir.join(format!("src/{module}.ft"))).unwrap();
                let key = format!("acme.coverage.{module}");
                coverage
                    .add_source(&key, &key, &format!("src/{module}.ft"), &source, &prog)
                    .unwrap();
            }
            let mut opts = Options::default();
            opts.test_coverage = Some(coverage.clone());
            let out = testing::run(&prog, "package", &opts);
            assert_eq!(out.failed, 0, "{:?}", out.records);
            let rs = coverage.records();
            let total = rs.last().unwrap();
            assert_eq!(
                total.get("lines").unwrap().get("hit").unwrap().as_i64(),
                Some(3)
            );
            assert_eq!(
                total.get("failures").unwrap().get("hit").unwrap().as_i64(),
                Some(1)
            );
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn imported_failures_use_root_aliases_and_pinned_versions() {
    let mut prog = fixture::build("error A { code: \"same.code\"\n}\nfunc unused() {}\n");
    let mut error = prog.types.iter().find(|t| t.name == "A").unwrap().clone();
    prog.types.retain(|t| t.name != "A");
    for version in ["1.0.0", "2.0.0"] {
        error.module = format!("dep.api@{version}");
        error.name = format!("A@{}", error.module);
        prog.types.push(error.clone());
    }
    let imports = std::collections::BTreeMap::from([
        ("dep".into(), "dep.api@1.0.0".into()),
        ("dep.api".into(), "dep.api@1.0.0".into()),
    ]);
    for import in ["dep", "dep.api"] {
        let mut c = Coverage::default();
        let src = format!("import {import} {{ A }}\ntry func f() Int fails A {{ fail A() }}\n");
        c.add_source_with_imports("main", "unit", "unit.ft", &src, &prog, &imports)
            .unwrap();
        let site = [fortis_mir::SourcePoint {
            module: "main".into(),
            line: 2,
            column: 1,
        }];
        c.failure(&site, "A@dep.api@2.0.0");
        assert_eq!(
            c.records()[0]
                .get("failures")
                .unwrap()
                .get("hit")
                .unwrap()
                .as_i64(),
            Some(0)
        );
        c.failure(&site, "A@dep.api@1.0.0");
        assert_eq!(
            c.records()[0]
                .get("failures")
                .unwrap()
                .get("hit")
                .unwrap()
                .as_i64(),
            Some(1)
        );
    }
}
