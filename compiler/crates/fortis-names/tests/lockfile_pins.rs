//! D-2039 (X-1297): a lockfile's pins verify the build, not the text, and stop no reading; a lockfile whose text cannot
//! be read stops every one. `lock::is_pin` tells them apart (tests/cases/names/lockfile_pins.json, shared with the
//! reference's tests/python/diagnostic_records/test_lockfile_pins.py).
use fortis_names::lock::{is_pin, load_records, Pins};
use fortis_testkit::Json;
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn check(input: &Json, expect: &Json) {
    let folder = std::env::temp_dir().join(format!("fortis-p4-pins-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(folder.join("project.yaml"), "name: app\nversion: 1\n").unwrap();
    std::fs::write(folder.join("fortis.lock"), input.get("lock").unwrap().as_str().unwrap()).unwrap();
    let records = load_records(&folder, folder.parent().unwrap(), Pins::Packages, false);
    std::fs::remove_dir_all(&folder).unwrap();
    let got = Json::Arr(records.iter().map(|r| Json::Arr(vec![Json::str(&r.code), Json::Int(r.line as i64), Json::Bool(is_pin(r))])).collect());
    assert_eq!(&got, expect);
}

#[test]
fn a_differing_digest_is_a_pin() {
    let r = fortis_diag::Record::new("E-NAM-021", "the digest of the compiler differs from the lockfile: found a, pinned b", "PROG-ARC-04", "fortis.lock", 1, 1, Json::Null);
    assert!(is_pin(&r));
}

fortis_testkit::case_tests!("names/lockfile_pins.json", check;
    pin_root_disagreement, not_pin_repeated_root, not_pin_control_character, not_pin_wrong_schema, fresh_lock_has_no_records
);
