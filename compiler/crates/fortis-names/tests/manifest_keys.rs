//! v0.9 S0: `specs` and `features` are manifest keys, stored raw for feature tracing (X-349, X-1195); every other key
//! is still refused (tests/cases/names/manifest_keys.json, shared with the reference's
//! tests/python/diagnostic_records/test_manifest_keys.py).
use fortis_diag::Json;
use fortis_names::project::{read_manifest, MValue};
use std::sync::atomic::{AtomicUsize, Ordering};
static NEXT: AtomicUsize = AtomicUsize::new(0);

fn value(v: &MValue) -> Json {
    match v {
        MValue::Str(s) => Json::str(s),
        MValue::List(items) => Json::strs(items.clone()),
        MValue::Map(pairs) => Json::Obj(pairs.iter().map(|(k, v)| (k.clone(), Json::str(v))).collect()),
    }
}

fn check(input: &Json, expect: &Json) {
    let folder = std::env::temp_dir().join(format!("fortis-s0-keys-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("project.yaml");
    std::fs::write(&path, input.get("manifest").unwrap().as_str().unwrap()).unwrap();
    let read = read_manifest(&path);
    std::fs::remove_dir_all(&folder).unwrap();
    match expect.get("error").unwrap() {
        Json::Str(wanted) => assert!(read.as_ref().err().is_some_and(|e| e.0.contains(wanted.as_str())), "{:?}", read.err().map(|e| e.0)),
        _ => {
            let manifest = read.unwrap_or_else(|e| panic!("{}", e.0));
            for key in ["specs", "features"] {
                let got = manifest.iter().find(|(k, _)| k == key).map_or(Json::Null, |(_, v)| value(v));
                assert_eq!(&got, expect.get(key).unwrap(), "{key}");
            }
        }
    }
}

fortis_testkit::case_tests!("names/manifest_keys.json", check;
    specs_and_features_stored_raw, quoted_feature_line_refused, specs_as_one_value, manifest_without_the_keys, singular_spec_still_refused,
    // a repeated top-level key (LR 4.1; X-1225, D-1753)
    repeated_specs_refused, repeated_specs_refused_either_order, repeated_features_refused, repeated_entry_refused,
    repeated_name_refused_with_same_value, repeated_key_with_spacing_refused, repeated_dependencies_section_refused,
    repeated_empty_section_refused, repeated_unknown_key_refused_as_repeat, repeated_lint_section_keeps_its_message,
    nested_key_named_like_top_level_kept,
    // a repeated key inside any section, at its line (LR 4.1; X-1229, D-1765, D-1910)
    repeated_dependency_refused, repeated_dependency_refused_either_order,
    repeated_dependency_with_same_version_refused, repeated_dependency_quoted_once_refused,
    repeated_dependency_after_others_refused, repeated_kits_key_refused, repeated_targets_key_refused,
    repeated_exports_key_refused, repeated_lint_key_quoted_once_refused, repeated_feature_refused,
    repeated_key_names_its_line, repeated_top_level_key_names_its_line,
    // each key's shape (LR 4.1; X-1229, D-1766)
    dependencies_as_list_refused, dependencies_as_value_refused, dependencies_as_flow_map_refused,
    dependency_without_version_refused, dependency_version_as_list_refused, dependency_as_nested_section_refused,
    dependency_without_name_refused, empty_dependencies_section_kept, entry_as_list_refused, entry_as_section_refused,
    entry_without_value_refused, name_as_list_refused, name_as_flow_map_refused, version_as_list_refused,
    schema_as_list_refused, root_as_section_refused, quoted_values_kept, exports_as_value_refused,
    exports_as_section_refused, exports_as_block_sequence_refused, exports_list_left_open_refused,
    empty_exports_list_kept, kits_as_value_refused, kits_and_targets_lists_kept, targets_without_value_refused,
    first_misshapen_key_in_manifest_order,
    // a package's name is LR 3.3's, and seen (D-2035)
    name_with_zero_width_space_refused, name_with_language_tag_refused, name_with_byte_order_mark_refused,
    name_with_hyphen_refused, name_with_upper_case_refused, name_with_empty_segment_refused,
    name_starting_with_digit_refused, dotted_name_with_digits_and_underscores_kept, quoted_name_kept,
    // a quoted value ends at its closing quote, and only blanks and a comment follow it (LR 4.1; X-1337)
    text_after_a_closing_quote_refused, word_after_a_closing_quote_refused, text_after_a_closing_single_quote_refused,
    quote_closed_twice_refused, unclosed_quote_refused, dependency_text_after_a_closing_quote_refused,
    list_item_text_after_a_closing_quote_refused, edition_text_after_a_closing_quote_refused,
    closing_quote_then_comment_kept, closing_quote_then_blanks_kept, hash_and_other_quote_inside_quotes_kept
);
