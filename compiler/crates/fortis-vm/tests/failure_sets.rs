//! Shared runtime regressions: type facts reach MIR and survive VM execution.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn check(input: &Json, expect: &Json) {
    let program = fixture::build(input.get("source").unwrap().as_str().unwrap());
    let observed = fortis_vm::run_main(&program, "rc1.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(Json::strs(observed.out), *expect);
}

fortis_testkit::case_tests!("runtime/failure_sets.json", check;
closed_match,
bounded_callback,
constructor_failure,
handler_residual,
qualified_pattern,
bounded_interface,
aspect_replaces_failures,
aspect_recovers_failure,
aspect_result_specialisation,
aspect_outer_hook_to_inner_handler
);

#[test]
fn message_payload_is_distinct_from_failure_message() {
    let program = fixture::build(r#"
import fortis.host { Console }
error RowProblem {
  code: "unit.row"
  payload { column: String, message: String }
  message: "${column}: ${message}"
}
recovers func main(console: Console) {
  let problem = RowProblem(column: "active: flag", message: "stored value is invalid")
  match move problem {
    is RowProblem(column: column, message: message) => {
      console.print(column)
      console.print(message)
    }
  }
}
"#);
    let observed = fortis_vm::run_main(&program, "data-error.ft", &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    assert_eq!(observed.out, vec!["active: flag", "stored value is invalid"]);
}
