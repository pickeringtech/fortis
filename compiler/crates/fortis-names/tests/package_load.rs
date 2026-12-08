//! D-285: load refusals use the same schema and message as the reference command.
use fortis_diag::{Json, Record};
use fortis_names::{project::read_manifest, resolve::manifest_record};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);
fn check(input: &Json, expect: &Json) {
    let folder = std::env::temp_dir().join(format!("fortis-h-load-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("project.yaml");
    match input.get("manifest").unwrap() {
        Json::Null => {},
        Json::Str(text) => std::fs::write(&path, text).unwrap(),
        value => {
            let bytes = if let Some(bytes) = value.get("bytes").and_then(Json::as_arr) {
                bytes.iter().map(|b| b.as_i64().unwrap() as u8).collect::<Vec<_>>()
            } else {
                value.get("repeat").unwrap().as_str().unwrap().repeat(value.get("count").unwrap().as_i64().unwrap() as usize).into_bytes()
            };
            std::fs::write(&path, bytes).unwrap();
        }
    }
    let error = read_manifest(&path).unwrap_err();
    let record = manifest_record(&error, &path.display().to_string());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(3).unwrap();
    let shown = fortis_diag::paths::shown(path.strip_prefix(root).unwrap_or(&path));
    let expected = Json::parse(&expect.to_line().replace("{manifest}", &shown)).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(record.validate().is_empty());
    assert_eq!(record.to_json(), expected);
    assert!(Record::from_json(&expected).is_some());
}
fortis_testkit::case_tests!("diagnostics/package_load.json", check;
    unknown_policy, missing_name, missing_version, missing_manifest, invalid_utf8, manifest_bytes, manifest_lines,
    // a manifest's shape is LANG-04-10's (D-1762)
    feature_shape, specs_outside_the_package, repeated_key,
    // a repeated or mis-shaped key's record sits at its line (X-1229; D-1765, D-1766, D-1910)
    repeated_dependency_at_its_line, misshapen_key_at_its_line, misshapen_dependency_at_its_line,
    // a control character or a line separator is refused at its line, and a refusal of `lint`, `specs` or `features`
    // sits at the line it concerns (X-1298)
    control_character_at_its_line, control_character_on_a_later_line, line_separator_at_its_line,
    lone_carriage_return_at_its_line, control_character_in_a_comment, next_line_character_at_its_line,
    feature_repeated_key_at_its_line, feature_repeated_module_at_its_line, feature_unwrapped_at_its_line,
    features_not_a_section_at_its_line, specs_as_section_at_its_line, lint_flow_map_at_its_line,
    lint_unknown_key_at_its_line, lint_level_at_its_line, lint_enable_at_its_line
);
