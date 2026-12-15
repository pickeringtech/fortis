//! Platform 2.3: the `application` head's schema and elaboration (v0.3 R2, X-895), over the case table
//! `checker/heads.py` runs too (tests/cases/heads/application.json).
use fortis_di::application::{elaborate, SERVER_ALIAS, CLIENT_ALIAS, HOST_ALIAS, RULE, RUNTIME_ALIAS, SECURITY_ALIAS};
use fortis_diag::Json;

fn check(input: &Json, expect: &Json) {
    let source = input.as_str().expect("a module's text");
    let e = elaborate(source);
    let problems: Vec<Json> = e
        .problems
        .iter()
        .map(|p| Json::Arr(vec![Json::str(p.code), Json::Int(p.line as i64), Json::Int(p.col as i64), Json::str(&p.entry)]))
        .collect();
    assert_eq!(Json::Arr(problems), *expect.get("problems").unwrap());
    for p in &e.problems {
        assert_eq!(p.record("x.ft").rule, RULE);
    }
    let lines: Vec<&str> = source.split('\n').collect();
    let Some(Json::Arr(class)) = expect.get("class") else {
        assert_eq!(e.text, source);
        assert!(e.origins.is_none());
        return;
    };
    let out: Vec<&str> = e.text.split('\n').collect();
    // the five kit imports come first, then the module as written, then the class
    let imports = [
        format!("import fortis.host as {HOST_ALIAS}"),
        format!("import fortis.runtime as {RUNTIME_ALIAS}"),
        format!("import fortis.security as {SECURITY_ALIAS}"),
        format!("import fortis.http.client as {CLIENT_ALIAS}"),
        format!("import fortis.http.server as {SERVER_ALIAS}"),
    ];
    assert_eq!(out[..5], imports.iter().map(String::as_str).collect::<Vec<_>>()[..]);
    assert_eq!(out[5..5 + lines.len()], lines[..]);
    let want: Vec<&str> = class.iter().map(|l| l.as_str().unwrap()).collect();
    assert_eq!(out[5 + lines.len()..], want[..]);
    assert_eq!(e.source_lines, lines.len() + 5);
    let origins = e.origins.unwrap();
    assert_eq!(origins[5..5 + lines.len()], (1..=lines.len()).collect::<Vec<_>>()[..]);
    let o = expect.get("origins").unwrap();
    assert_eq!(origins[5 + lines.len() + 1] as i64, o.get("class").unwrap().as_i64().unwrap());
    assert_eq!(origins[5 + lines.len() + 2] as i64, o.get("run").unwrap().as_i64().unwrap());
}

fortis_testkit::case_tests!("heads/application.json", check;
    p23_reference_head,
    p23_default_deadline_unexported,
    p23_qualified_state_and_multiline_routes,
    p23_no_head_reads_as_written,
    p23_a_module_that_does_not_parse_is_the_syntax_checks,
    p23_a_prefix_or_parameters_are_the_syntax_checks,
    p23_elaborated_text_reads_as_written,
    p23_state_and_routes_required,
    p23_empty_head,
    p23_routes_not_empty,
    p23_unknown_and_repeated_entries,
    p23_route_listed_twice,
    p23_list_forms,
    p23_deadline_positive_duration,
    p23_state_names_a_plain_type,
    x930_metrics_listed,
    x930_metrics_empty,
    x930_metrics_forms,
    x930_metrics_entry_forms,
    x930_metric_listed_twice,
    x930_metrics_written_twice,
    x929_caller_names_the_authenticators_type,
    x929_caller_through_an_alias,
    x929_caller_forms,
    x929_caller_takes_no_type_arguments,
    x1366_files_names_a_folder,
    x1366_files_names_a_folder_in_a_folder,
    x1366_files_empty_refused,
    x1366_files_absolute_refused,
    x1366_files_parent_refused,
    x1366_files_parent_inside_refused,
    x1366_files_here_refused,
    x1366_files_here_first_refused,
    x1366_files_parent_escaped_refused,
    x1366_files_trailing_slash_refused,
    x1366_files_two_slashes_refused,
    x1366_files_hidden_refused,
    x1366_files_hidden_inside_refused,
    x1366_files_trailing_dot_refused,
    x1366_files_backslash_refused,
    x1366_files_drive_refused,
    x1366_files_home_refused,
    x1366_files_space_refused,
    x1366_files_other_letters_refused,
    x1366_files_interpolated_refused,
    x1366_files_a_name_refused,
    x1366_files_a_number_refused,
    x1366_files_joined_refused,
    x1366_files_raw_refused,
    x1366_files_a_list_refused,
    x1366_files_twice,
    x1366_files_own_source_refused,
    x1366_files_own_source_folder_refused,
    x1366_files_own_tests_refused,
    x1366_files_own_config_refused,
    x1366_files_own_build_refused,
    x1366_files_own_target_refused,
    x1366_files_own_other_case_refused,
    x1366_files_own_source_capitals_refused,
    x1366_files_a_name_like_the_packages_own,
);

#[test]
fn database_readiness_fields_are_elaborated_in_order() {
    for row in fortis_testkit::read_cases("heads/database_readiness.json") {
        let fields=row.expect.as_arr().unwrap();
        let source=row.input.as_str().or_else(|| row.input.get("source").and_then(|s|s.as_str())).unwrap();
        let (text,origins)=if let Some(fortis_testkit::Json::Obj(files))=row.input.get("files") {
            let root=std::env::temp_dir().join(format!("fortis-readiness-{}",std::process::id()));
            for (name,content) in files {
                let path=root.join(name);std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path,content.as_str().unwrap()).unwrap();
            }
            let file=root.join("src/main.ft");std::fs::write(&file,source).unwrap();
            let result=fortis_di::application::database_readiness_at(source,&file);
            std::fs::remove_dir_all(root).unwrap();result
        } else { fortis_di::application::database_readiness(source) };
        if fields.is_empty() { assert_eq!(text,source);assert!(origins.is_none()); }
        else {
            let checks=fields.iter().map(|f| format!("self.{}.reachable()",f.as_str().unwrap())).collect::<Vec<_>>().join(" && ");
            assert!(text.contains(&format!("=> {checks}")),"{}: {text}",row.name);
            assert_eq!(text.split('\n').count(),origins.unwrap().len());
            assert_eq!(fortis_di::application::database_readiness(&text),(text.clone(),None));
        }
    }
}
