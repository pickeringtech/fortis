//! The runtime adapter must keep generic field types and optional titles in generated Rust.
fn build(source: &str) -> fortis_mir::Program {
    std::thread::scope(|scope| {
        std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn_scoped(scope, || {
            let lib = fortis_mir::build::LibIndex::load(&fortis_names::library::repo_root());
            fortis_mir::build_source(source, "web.ft", &lib).unwrap()
        }).unwrap().join().unwrap()
    })
}
#[test]
fn page_titles_and_generic_form_schemas_lower() {
    let program = build(r#"import fortis.web.ssr { Html, Body, Page }
import fortis.web.forms { Shown }
class Fields[T] { value: T }
func page(body: Html[Body]) Page { return Page.html(body) }
func title(body: Html[Body]) Page { return Page.html(body, title: "Title") }
func custom(body: Html[Body], title: String<scalars: 1..200>?) Page { return Page.html(body, title: title) }
func main() { let shown = Shown[Fields[Int<1..100>]].blank()
 discard shown.text("value")
 discard shown.input("value", label: "Value") }
"#);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "web".into(), file: "web.ft".into(), decl_files: vec![], tests: false };
    let code = fortis_lower::lower(&program, &options).unwrap().main_rs;
    assert!(code.contains("map(|s: &str| s.to_string())"), "{code}");
    assert!(code.contains("rt::web::blank"), "{code}");
    assert!(code.contains("rt::web::input_markup"), "{code}");
}

#[test]
fn caught_failure_code_materialises_owned_text() {
    let program = build(r#"error Bad {
  code: "test.bad"
}
try func bad() Int { fail Bad() }
recovers func main() {
  let mut failed = ""
  let count = bad() catch e { failed = e.code
    recover 0 }
}
"#);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "failure".into(), file: "failure.ft".into(), decl_files: vec![], tests: false };
    let code = fortis_lower::lower(&program, &options).unwrap().main_rs;
    assert!(code.contains("e.code.to_string()"), "{code}");
}

#[test]
fn host_start_failure_origin_is_the_authored_caller() {
    let source = include_str!("../../../../tests/cases/http/startup_review.ft");
    let program = build(&fortis_di::application::elaborate(source).text);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "startup".into(), file: "startup.ft".into(), decl_files: vec![], tests: false };
    let code = fortis_lower::lower(&program, &options).unwrap().main_rs;
    assert!(code.contains("failure.origin = \"main\""), "{code}");
}
