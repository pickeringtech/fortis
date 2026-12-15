//! Platform 4.1 (D-2326): a `model` is never a request parameter (`E-HTTP-002`), from the shared table
//! `tests/cases/http/model_params.json` that `tests/python/http_kit/test_model_params.py` reads too. A model is
//! elaborated before checking, as `fortisc check` does.
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let source = input.get("source").unwrap().as_str().unwrap();
    let dir = std::env::temp_dir();
    let file = dir.join(format!("fortis-model-params-{}-{}.ft", std::process::id(), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let file = file.to_string_lossy().to_string();
    let path = std::path::Path::new(&file);
    let text = fortis_di::source_text(path, source.to_string());
    let mut records = fortis_di::records(path);
    if records.is_empty() {
        let parsed = fortis_syntax::parse_module(&text).unwrap_or_else(|e| panic!("{e}: {text}"));
        records = fortis_types::check::check_parsed(&parsed, &file);
    }
    fortis_di::forget(path);
    let mut actual: Vec<_> = records.iter().map(|r| r.code.as_str()).collect();
    actual.sort();
    actual.dedup();
    let mut wanted: Vec<_> = expect.get("codes").unwrap().as_arr().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
    wanted.sort();
    assert_eq!(actual, wanted, "{source}\n{records:?}");
}

fortis_testkit::case_tests!("http/model_params.json", check;
    model_body_parameter,
    model_optional_body_parameter,
    model_query_parameter,
    model_method_parameter,
    model_accepted_type,
    model_result_ok,
    request_class_ok,
    request_class_coerced_to_model_ok,
    model_through_a_newtype,
    model_in_a_field,
    model_in_a_list,
    model_as_a_type_argument,
    model_in_an_optional_class,
    model_in_a_payload,
    model_in_an_accepted_type,
    model_in_a_query_class,
    request_classes_without_a_model_ok,
    model_in_a_response_ok
);
