//! v0.9 R11: each conformance/trace package gives the codes and exit status its expect.json pins (the reference's
//! tests/python/feature_tracing/test_trace.py reads the same files), and the views go both ways.
use fortis_diag::Json;
use fortis_trace::Traced;

fn fixture(name: &str) -> String {
    format!("{}/../../../conformance/trace/{name}/", env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn each_fixture_gives_its_codes_and_exit_status() {
    let base = format!("{}/../../../conformance/trace", env!("CARGO_MANIFEST_DIR"));
    let mut names: Vec<String> = std::fs::read_dir(&base).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    names.sort();
    assert!(names.len() >= 5);
    for name in names {
        let expect = Json::parse(&std::fs::read_to_string(format!("{base}/{name}/expect.json")).unwrap()).unwrap();
        let t = Traced::load(&fixture(&name)).unwrap();
        // a package whose reading refuses a module gives the judgement's records alone (D-2025)
        let records = if t.unparsed.is_empty() { t.trace(&[]).1 } else { t.refused.clone() };
        let mut codes: Vec<String> = records.iter().map(|r| r.code.clone()).collect();
        codes.sort();
        codes.dedup();
        let status = i64::from(!t.unparsed.is_empty() || records.iter().any(|r| r.severity == "error"));
        assert_eq!(Json::strs(codes), *expect.get("codes").unwrap(), "{name}");
        assert_eq!(Json::Int(status), *expect.get("exit").unwrap(), "{name}");
        assert!(records.iter().all(|r| r.validate().is_empty()), "{name}: a record fails the schema");
    }
}

#[test]
fn views_go_both_ways() {
    let dir = fixture("shop");
    let t = Traced::load(&dir).unwrap();
    let view = t.spec_view("SHOP-CHK-02").unwrap();
    let names: Vec<&str> = view.get("implemented_by").unwrap().as_arr().unwrap().iter().map(|d| d.get("declaration").unwrap().as_str().unwrap()).collect();
    assert_eq!(names, ["domain.orders.price", "domain.orders.EmptyCart"]);
    assert!(t.spec_view("SHOP-GLO-99").is_none(), "a heading inside a fence is no item");
    let file = fortis_trace::normal(&format!("{dir}src/checkout.ft"));
    let why = t.why(&file, 10).unwrap();
    assert_eq!(why.get("declaration").unwrap().as_str(), Some("checkout.Checkout.place"));
    assert_eq!(why.get("links").unwrap().as_arr().unwrap()[0].get("through").unwrap().as_str(), Some("checkout.Checkout"));
    assert!(t.why(&file, 2).is_none());
}

#[test]
fn errors_cover_the_package_and_warnings_the_traced_features() {
    let t = Traced::load(&fixture("malformed")).unwrap();
    let (rows, records) = t.trace(&["refunds".to_string()]);
    assert_eq!(rows.len(), 1, "refunds' spec is missing, so it has no item rows");
    assert!(!records.iter().any(|r| r.code == "E-TRC-002"), "orders' items are not traced");
    assert!(records.iter().any(|r| r.code == "E-TRC-004"));
    assert_eq!(t.unknown(&["refunds".to_string(), "nosuch".to_string()]), [&"nosuch".to_string()]);
}

/// D-1926: an `implements` line above a field or a constant, of a class or of the module, is a link (X-1209 counts
/// members), its documentation run starting above the member's aspects as a method's does.
#[test]
fn fields_and_constants_are_members() {
    let t = Traced::load(&fixture("members")).unwrap();
    let linked = |id: &str| -> Vec<String> {
        let view = t.spec_view(id).unwrap();
        view.get("implemented_by").unwrap().as_arr().unwrap().iter().map(|d| d.get("declaration").unwrap().as_str().unwrap().to_string()).collect()
    };
    assert_eq!(linked("BOX-02"), ["things.Box.size"]);
    assert_eq!(linked("BOX-03"), ["things.Box.limit"]);
    assert_eq!(linked("BOX-05"), ["things.origin"]);
    let file = fortis_trace::normal(&format!("{}src/things.ft", fixture("members")));
    assert_eq!(t.why(&file, 5).unwrap().get("declaration").unwrap().as_str(), Some("things.Box.size"));
    // an aspect between the run and the field
    let dir = std::env::temp_dir().join(format!("fortis-trace-members-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dir.join("specs")).unwrap();
    std::fs::write(dir.join("project.yaml"), "name: shop\nversion: 1.0.0\nentry: main\nspecs: [specs]\nfeatures:\n  box: { spec: specs/box.md, modules: [main] }\n").unwrap();
    std::fs::write(dir.join("specs/box.md"), "## BOX-01 A size\n\n## BOX-02 A limit\n").unwrap();
    std::fs::write(dir.join("src/main.ft"), "export class Box {\n  // implements BOX-01\n  @mark\n  export size: Int\n\n  // implements BOX-02\n  @mark(\"x\",\n    2)\n  const limit = 10\n}\n\nfunc main() {}\n").unwrap();
    let t = Traced::load(&format!("{}/", dir.display())).unwrap();
    let (_, records) = t.trace(&[]);
    assert!(!records.iter().any(|r| r.code == "E-TRC-002" || r.code == "E-TRC-003"), "{:?}", records.iter().map(|r| r.message.clone()).collect::<Vec<_>>());
    let _ = std::fs::remove_dir_all(&dir);
}
