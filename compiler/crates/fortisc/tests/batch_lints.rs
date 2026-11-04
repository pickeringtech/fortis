//! D-898: one `fortisc check` run over several packages gives each target the records of checking it alone, so a
//! dependency's warning reported for an earlier target is reported again (tests/cases/names/batch_lints.json, shared
//! with the reference's tests/python/diagnostic_records/test_batch_lints.py).
use fortis_diag::Json;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

fn observed(root: &Path, targets: &[&str]) -> BTreeMap<String, Vec<(String, String, i64)>> {
    let out = Command::new(env!("CARGO_BIN_EXE_fortisc")).current_dir(root).args(["check", "--json"]).args(targets).output().unwrap();
    let mut sections: BTreeMap<String, Vec<(String, String, i64)>> = BTreeMap::new();
    let mut current = None;
    for line in String::from_utf8(out.stdout).unwrap().lines() {
        if let Some(target) = line.strip_prefix("=== ") {
            current = Some(target.to_string());
            sections.entry(target.to_string()).or_default();
        } else if line.starts_with('{') {
            let r = Json::parse(line).unwrap();
            let entry = (r.get("code").and_then(Json::as_str).unwrap().to_string(), r.get("file").and_then(Json::as_str).unwrap().to_string(), r.get("line").and_then(Json::as_i64).unwrap());
            sections.get_mut(current.as_ref().unwrap()).unwrap().push(entry);
        }
    }
    for records in sections.values_mut() { records.sort(); }
    sections
}

#[test]
fn dependency_warning_in_every_target() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let table = Json::parse(&std::fs::read_to_string(root.join("tests/cases/names/batch_lints.json")).unwrap()).unwrap();
    for case in table.as_arr().unwrap() {
        let targets: Vec<&str> = case.get("input").unwrap().get("targets").unwrap().as_arr().unwrap().iter().map(|t| t.as_str().unwrap()).collect();
        let mut wanted: BTreeMap<String, Vec<(String, String, i64)>> = BTreeMap::new();
        for target in &targets {
            let mut rows: Vec<(String, String, i64)> = case.get("expect").unwrap().get(target).unwrap().as_arr().unwrap().iter().map(|row| {
                let row = row.as_arr().unwrap();
                (row[0].as_str().unwrap().to_string(), row[1].as_str().unwrap().to_string(), row[2].as_i64().unwrap())
            }).collect();
            rows.sort();
            wanted.insert(target.to_string(), rows);
        }
        assert_eq!(observed(root, &targets), wanted, "the batch");
        for target in &targets {
            assert_eq!(observed(root, &[target]).remove(*target), wanted.remove(*target), "{target} alone");
        }
    }
}
