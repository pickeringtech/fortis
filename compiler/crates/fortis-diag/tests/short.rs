//! `check --format json --short` (X-1374): a diagnostic record's fields at the defaults
//! reference/schemas/diagnostic.schema.json publishes are left out, and filling them back gives the record again;
//! tests/cases/diagnostics/short.json, which the reference's diagnostics.short reads too.
use fortis_diag::{filled, short, Json, Record};

fn check(input: &Json, expect: &Json) {
    assert_eq!(short(input), *expect);
    assert_eq!(filled(expect), *input);
    assert_eq!(filled(&short(input)), *input);
}

fortis_testkit::case_tests!("diagnostics/short.json", check;
    short_leaves_out_every_default,
    short_keeps_a_value_that_is_not_the_default,
    short_leaves_out_empty_text_and_lists,
    short_compares_values_with_their_types,
    short_leaves_out_only_the_fields_its_class_defaults,
    short_keeps_a_correction_whole,
    short_leaves_a_runtime_record_whole,
    short_keeps_a_status_that_is_not_the_default
);

/// Every record of the shared record tables that the schema accepts comes back whole from its short form, and its
/// short line is its compact line with the defaults left out.
#[test]
fn every_valid_record_of_the_tables_fills_back() {
    let mut seen = 0;
    for table in ["diagnostics/records.json", "diagnostics/malformed.json"] {
        for row in fortis_testkit::read_cases(table) {
            if fortis_diag::validate_json(&row.input).is_empty() {
                assert_eq!(filled(&short(&row.input)), row.input, "{table} {}", row.name);
                if let Some(r) = Record::from_json(&row.input) {
                    assert_eq!(r.to_short_line(), short(&r.to_json()).to_record_line());
                    assert!(r.to_short_line().len() <= r.to_json_line().len());
                }
                seen += 1;
            }
        }
    }
    assert!(seen > 20, "{seen} records");
}
