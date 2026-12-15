//! Platform 4.1, 4.5 (v0.3 R5, R10, R11, R20): the HTTP kit's validator, from the shared table
//! `tests/cases/http/endpoints.json` that `tests/python/http_kit/test_endpoints.py` reads too.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.get("source").unwrap().as_str().unwrap();
    let parsed = fortis_syntax::parse_module(source).unwrap();
    let records = fortis_types::check::check_parsed(&parsed, "mopup.ft");
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{records:?}");
}

fortis_testkit::case_tests!("forms/fields.json", check;
    field_upload, field_optional_upload, field_upload_list, field_upload_nested_optional, field_upload_alias, field_upload_shadow,
    upload_json_body, upload_query, upload_result, file_limit_upload, file_limit_constructor, file_limit_without_upload,
    file_limit_json_endpoint, file_limit_null_without_upload, shown_input_upload, upload_members,
    download_result, download_parameter, download_in_list,
    field_int,
    field_refined_int,
    field_string,
    field_bool,
    field_optional,
    field_secret, field_refined_secret, field_optional_refined_secret, field_secret_optional_inner, field_secret_refined_integer,
    field_optional_secret,
    field_float,
    field_list,
    field_nested_optional,
    field_bad_secret,
    field_record,
    method_get,
    method_post,
    method_put,
    method_patch,
    method_delete,
    second_body,
    form_path,
    not_class,
    field_enum,
    field_payload,
    shown_text_known,
    shown_text_missing,
    shown_text_variable,
    shown_error_known,
    shown_error_missing,
    shown_error_variable,
    shown_input_known,
    shown_input_missing,
    shown_input_variable,
    method_head,
    form_second_form,
    form_path_beside_body,
    form_generic_class,
    form_generic_bad,
    form_alias,
    form_shadow,
    shown_named,
    shown_escaped,
    shown_raw,
    shown_shadow
);
