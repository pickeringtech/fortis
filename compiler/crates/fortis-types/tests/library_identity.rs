//! The standard library is known by identity, never by spelling (D-3020 to D-3023): a package named `fortisapp` is a
//! program's like any other, a package named `fortis` or `fortis.…` is refused (LR 4.1), and a constant calls only the
//! library's `of` and a derived `default` (LR 5.1). Both checkers read the table:
//! tests/python/nominal_identity/test_library_identity.py.
use std::sync::atomic::{AtomicUsize, Ordering};

use fortis_testkit::Json;

static NEXT: AtomicUsize = AtomicUsize::new(0);

fn records_of(input: &Json) -> Vec<fortis_diag::Record> {
    if let Some(source) = input.get("source").and_then(Json::as_str) {
        let parsed = fortis_syntax::parse_module(source).unwrap();
        return fortis_types::check::check_parsed(&parsed, "library_identity.ft");
    }
    let temp = std::env::temp_dir().join(format!("fortis-library-identity-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let folder = temp.join("package");
    std::fs::create_dir_all(folder.join("src")).unwrap();
    std::fs::write(folder.join("project.yaml"), input.get("manifest").unwrap().as_str().unwrap()).unwrap();
    let Json::Obj(files) = input.get("files").unwrap() else { panic!("files") };
    for (module, text) in files {
        std::fs::write(folder.join("src").join(format!("{module}.ft")), text.as_str().unwrap()).unwrap();
    }
    let records = fortis_types::check::check_package_dir(&folder, &temp);
    std::fs::remove_dir_all(&temp).unwrap();
    records
}

fn check(input: &Json, expect: &Json) {
    let found: Vec<_> = records_of(input).into_iter().filter(|r| r.severity == "error").collect();
    let mut codes: Vec<&str> = found.iter().map(|r| r.code.as_str()).collect();
    codes.sort();
    codes.dedup();
    let wanted: Vec<&str> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|c| c.as_str().unwrap()).collect();
    assert_eq!(codes, wanted, "{found:?}");
    if let Some(line) = expect.get("line") {
        let named: Vec<_> = found.iter().filter(|r| r.code == "E-NAM-001").collect();
        assert_eq!(named.len(), 1, "{named:?}");
        assert_eq!(&Json::Int(named[0].line as i64), line, "{named:?}");
        assert!(named[0].file.ends_with("project.yaml"), "{named:?}");
        assert_eq!(named[0].fields.get("candidates"), expect.get("candidates"), "{named:?}");
    }
}

#[test]
fn name_line_is_the_name_key() {
    assert_eq!(fortis_names::resolve::name_line("schema: fortis.project/v1\nname: fortis.x\n"), 2);
    assert_eq!(fortis_names::resolve::name_line("'name' : x\n"), 1);
    assert_eq!(fortis_names::resolve::name_line("names: x\nversion: 1\n"), 1);
}

fortis_testkit::case_tests!("types/library_identity.json", check;
    d3020_refinement_of_a_user_int_prefixed,
    d3020_refinement_of_a_user_int,
    d3020_authority_interface_prefixed,
    d3020_authority_interface,
    d3020_bodiless_prefixed_is_opaque,
    d3021_namespace_dotted,
    d3021_namespace_exact,
    d3021_namespace_name_after_a_comment,
    d3021_prefix_is_not_the_namespace,
    d3023_constant_calls_a_user_of,
    d3023_constant_calls_a_user_of_prefixed,
    d3023_constant_calls_a_library_of,
    d3023_constant_calls_a_hand_written_default,
    d3023_constant_calls_a_derived_default,
    d3023_field_default_calls_a_user_of,
    d3022_constant_hole_calls_a_function,
    d3022_constant_hole_calls_a_method,
    d3022_constant_hole_reads_a_constant,
    d3022_derived_default_runs_a_hand_written_one,
    d3022_derived_default_with_an_initialiser,
    d3111_constant_hole_calls_a_function_value,
    d3111_constant_hole_hand_written_display,
    d3111_constant_hole_display_inside_a_derived_one,
    d3111_constant_hole_display_in_a_list,
    d3111_constant_hole_nested_string,
    d3111_constant_hole_reads_a_field_of_a_constant,
    d3111_field_default_hole_calls_a_function,
    d3111_constant_hole_library_of_with_type_arguments,
    d3111_constant_hole_derived_display,
    d3111_derived_default_tuple_field,
    d3116_route_group_read_as_a_value,
    d3116_route_group_built_in_a_body,
    d3116_kit_group_passed_as_a_value,
    d3116_route_groups_in_a_head_and_a_group,
    d3116_program_class_named_routes,
    d3065_name_line_is_top_level,
);
