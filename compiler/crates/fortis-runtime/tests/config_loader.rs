//! The configuration loader's core (Platform 10.1; v0.3 R8, X-905) over the shared case table that
//! interpreter/config.py also passes: tests/cases/config/loader.json.
use fortis_runtime::config::{initialised_text, load, set_at, ConfigFailure, Field, FileText, Inputs, Kind, Schema, Tree, Value};
use fortis_testkit::Json;

fn fields(j: &Json) -> Vec<Field> {
    j.as_arr()
        .unwrap()
        .iter()
        .map(|f| {
            let num = |k: &str| f.get(k).and_then(Json::as_i64).map(i128::from);
            let kind = match f.get("type").and_then(Json::as_str).unwrap() {
                "bool" => Kind::Bool,
                "int" => Kind::Int { lo: num("lo").unwrap(), hi: num("hi").unwrap() },
                "string" => Kind::Str { lo: num("lo"), hi: num("hi") },
                "secret" => Kind::Secret,
                "section" => Kind::Section(fields(f.get("fields").unwrap())),
                other => panic!("unknown field type {other}"),
            };
            Field {
                name: f.get("name").and_then(Json::as_str).unwrap().to_string(),
                kind,
                optional: f.get("optional").and_then(Json::as_bool).unwrap_or(false),
                default: f.get("default").and_then(Json::as_bool).unwrap_or(false),
            }
        })
        .collect()
}

fn tree_json(t: &Tree) -> Json {
    Json::obj(t.iter().map(|(k, v)| {
        let j = match v {
            Value::Bool(b) => Json::Bool(*b),
            Value::Int(n) => Json::Int(*n as i64),
            Value::Str(s) | Value::Secret(s) => Json::str(s.as_str()),
            Value::Section(sub) => tree_json(sub),
        };
        (k.clone(), j)
    }))
}

fn failure_json(f: &ConfigFailure) -> Json {
    Json::obj([("code", Json::str(f.code)), ("key", Json::str(f.key.as_str())), ("source", Json::str(f.source.as_str())), ("reason", Json::str(f.reason.as_str()))])
}

pub fn run(input: &Json) -> Json {
    let schema = Schema { fields: fields(input.get("schema").unwrap().get("fields").unwrap()) };
    let inputs = input.get("inputs").unwrap();
    let environment: Vec<(String, String)> = match inputs.get("environment") {
        Some(Json::Obj(m)) => m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string())).collect(),
        _ => vec![],
    };
    let files = match inputs.get("files") {
        Some(Json::Obj(m)) => m.clone(),
        _ => Default::default(),
    };
    let read = |path: &str| match files.get(path) {
        None => FileText::Missing,
        Some(Json::Null) => FileText::NotText,
        Some(j) => FileText::Text(j.as_str().unwrap().to_string()),
    };
    let world = inputs.get("dotenv_world_readable").and_then(Json::as_bool).unwrap_or(false);
    let readable = || world;
    let args: Vec<String> = inputs.get("args").and_then(Json::as_arr).map(|a| a.iter().map(|x| x.as_str().unwrap().to_string()).collect()).unwrap_or_default();
    match load(&schema, &Inputs { environment, read: &read, dotenv_world_readable: &readable, args }) {
        Ok(t) => Json::obj([("value", tree_json(&t))]),
        Err(f) => Json::obj([("failure", failure_json(&f))]),
    }
}

fn check(input: &Json, expect: &Json) {
    let actual = run(input);
    assert_eq!(&actual, expect, "\nactual   {}\nexpected {}", actual.to_line(), expect.to_line());
}

fortis_testkit::case_tests!("config/loader.json", check;
    defaults_only,
    base_yaml_sets_values,
    stage_file_overrides_base,
    stage_from_environment,
    dotenv_overrides_stage_file,
    environment_overrides_dotenv,
    arguments_override_environment,
    argument_value_follows_flag,
    nested_keys_in_each_layer,
    yaml_null_keeps_lower_layer,
    secret_from_dotenv,
    secret_from_environment,
    secret_in_file_refused,
    secret_reference_in_file_refused,
    secret_null_in_file_allowed,
    secret_on_command_line_refused,
    unknown_file_key,
    unknown_nested_file_key,
    file_key_spelled_as_field_unknown,
    unknown_environment_key,
    unprefixed_environment_ignored,
    unknown_argument,
    argument_without_value,
    positional_argument,
    argument_followed_by_flag,
    empty_argument_key,
    duplicate_argument,
    not_an_integer,
    quoted_integer_in_yaml,
    outside_refinement,
    huge_integer_outside,
    negative_integer,
    plus_sign_not_an_integer,
    not_a_bool,
    quoted_bool_in_yaml,
    string_too_long,
    string_empty_refused,
    scalars_not_bytes,
    unbounded_optional_string,
    credential_named_field,
    credential_in_url,
    url_without_userinfo,
    credential_word_inside_another_word,
    section_given_value,
    section_given_value_in_file,
    leaf_given_mapping,
    duplicate_yaml_key,
    duplicate_nested_yaml_key,
    yaml_comments_and_blank_lines,
    yaml_double_quoted_escapes,
    yaml_single_quote_doubled,
    yaml_comment_after_quote,
    yaml_text_after_quote,
    yaml_tab_indent,
    yaml_sequence_refused,
    yaml_flow_refused,
    yaml_bad_dedent,
    yaml_first_line_indented,
    yaml_deeper_after_value,
    yaml_no_space_after_colon,
    yaml_unterminated_quote,
    yaml_unknown_escape,
    yaml_dotted_key_refused,
    yaml_crlf_lines,
    yaml_not_utf8,
    yaml_empty_section_is_unset,
    yaml_nested_two_levels,
    dotenv_comments_and_quotes,
    dotenv_bad_line,
    dotenv_space_before_equals,
    dotenv_duplicate,
    dotenv_unknown_key,
    dotenv_outside_development,
    dotenv_in_test_stage,
    dotenv_world_readable,
    stage_name_refused,
    missing_required,
    missing_required_in_section,
    required_all_set,
    untouched_section_takes_initialiser,
    touched_section_needs_its_fields,
    first_failure_wins,
    conversion_in_field_order,
    later_layer_replaces_bad_value,
    spellings_split_case_changes,
    credential_from_its_initialiser,
    credential_optional_with_initialiser,
    credential_optional_without_initialiser_loads,
    credential_in_a_section_from_its_initialiser,
    credential_optional_in_a_section_without_initialiser_loads,
    credential_set_in_a_visited_section_still_from_the_layer,
    credential_secret_with_initialiser_loads,
    integer_of_4400_digits_is_outside,
    integer_of_4400_negative_digits_is_outside,
    integer_leading_zeros_do_not_count,
    integer_of_40_digits_is_outside,
    two_fields_one_spelling_set_the_first,
    two_fields_one_environment_name_set_the_first,
    userinfo_inside_an_argument,
    userinfo_inside_the_environment,
    userinfo_inside_a_file,
    userinfo_after_another_url,
    a_url_without_userinfo_then_a_mail_address,
    a_url_ends_at_a_space_before_an_at_sign,
    a_mail_address_is_no_url
);

/// Every row of another table, named by FORTIS_CONFIG_CASES (a path), when that is set: a differential run against
/// generated rows from interpreter/config.py.
#[test]
fn rows_of_a_named_table() {
    let Ok(path) = std::env::var("FORTIS_CONFIG_CASES") else { return };
    let text = std::fs::read_to_string(&path).unwrap();
    let mut bad = vec![];
    for row in fortis_testkit::parse_cases(&text).unwrap() {
        let actual = run(&row.input);
        if actual != row.expect {
            bad.push(format!("{}: actual {} expected {}", row.name, actual.to_line(), row.expect.to_line()));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
}

/// X-953, D-1142: the text an initialiser gave a string field no layer set, judged after the load (interpreter/
/// config.py's `initialised` is the same rule).
#[test]
fn userinfo_from_an_initialiser_fails() {
    let f = initialised_text("db.url", "postgres://u:p@h/db").unwrap_err();
    assert_eq!((f.code, f.key.as_str(), f.source.as_str(), f.reason.as_str()), ("config.credential", "db.url", "initialiser", "carries a credential but is not a Secret"));
    assert!(initialised_text("db.url", "postgres://h/db").is_ok());
    assert!(initialised_text("note", "not a url @ all").is_ok());
}

#[test]
fn set_at_finds_a_leaf_a_layer_set() {
    let tree: Tree = vec![("port".into(), Value::Int(80)), ("db".into(), Value::Section(vec![("url".into(), Value::Str("x".into()))]))];
    assert!(set_at(&tree, &["port"]));
    assert!(set_at(&tree, &["db", "url"]));
    assert!(!set_at(&tree, &["db", "host"]));
    assert!(!set_at(&tree, &["other", "url"]));
    assert!(!set_at(&tree, &[]));
}
