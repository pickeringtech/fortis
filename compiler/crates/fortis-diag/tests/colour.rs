//! The parts of a record's text (X-1363), the table shared with tests/python/diagnostic_records/test_record_colour.py.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let text = input.get("text").unwrap().as_str().unwrap();
    let want: Vec<(Option<String>, String)> = expect.get("spans").unwrap().as_arr().unwrap().iter()
        .map(|s| { let s = s.as_arr().unwrap(); (s[0].as_str().map(String::from), s[1].as_str().unwrap().to_string()) }).collect();
    let got: Vec<(Option<String>, String)> = fortis_diag::colour::spans(text).into_iter().map(|(p, t)| (p.map(String::from), t)).collect();
    assert_eq!(got, want);
    let mut plain = fortis_diag::colour::painted(text);
    while let Some(i) = plain.find("\u{1b}[") {
        let end = i + plain[i..].find('m').unwrap();
        plain.replace_range(i..=end, "");
    }
    assert_eq!(plain, text);
}

fortis_testkit::case_tests!("records/colour.json", check;
    colour_a_diagnostic_its_fields_and_its_correction,
    colour_a_warning,
    colour_a_windows_path,
    colour_a_log,
    colour_a_log_without_fields,
    colour_an_error_log_of_a_request,
    colour_a_log_with_fields_of_a_request,
    colour_a_log_that_quotes,
    colour_a_failure,
    colour_a_failure_with_a_message_and_notes,
    colour_a_failure_without_a_place,
    colour_an_access_that_succeeded,
    colour_an_access_that_was_refused,
    colour_an_access_that_failed,
    colour_a_test_that_passed,
    colour_a_test_that_failed,
    colour_a_test_that_stopped,
    colour_a_defect,
    colour_a_propertys_input,
    colour_text_of_another_kind,
    colour_nothing,
    colour_text_past_ascii,
    colour_words_that_only_look_like_a_record
);
