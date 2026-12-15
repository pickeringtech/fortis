//! Field specialisation and nominal identity at the typed runtime boundary.
fn build(source: &str) -> fortis_mir::Program {
    std::thread::scope(|scope| {
        std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn_scoped(scope, || {
            let lib = fortis_mir::build::LibIndex::load(&fortis_names::library::repo_root());
            fortis_mir::build_source(source, "web.ft", &lib).unwrap()
        }).unwrap().join().unwrap()
    })
}
#[test]
fn schemas_substitute_generic_fields_and_preserve_bounds() {
    let program = build("import fortis.web.forms { Form }\nclass Fields[T] { value: T }\nfunc f(form: Form[Fields[Int<1..100>]]) {}\n");
    let f = program.functions.iter().find(|f| f.label == "function f").unwrap();
    let ty = &f.locals[f.params[0].local as usize].ty;
    let got = fortis_mir::web::schema(&program, ty).unwrap();
    let expected = fortis_diag::Json::parse(r#"[{"name":"value","optional":false,"kind":"int","min":"-9223372036854775808","max":"9223372036854775807","lo":"1","hi":"100"}]"#).unwrap();
    assert_eq!(got, expected);
}
#[test]
fn a_user_page_is_not_an_html_response() {
    let program = build("class Page {}\nfunc f() Page { return Page() }\n");
    let f = program.functions.iter().find(|f| f.label == "function f").unwrap();
    assert!(!fortis_mir::web::page(&program, &f.ret));
}
#[test]
fn endpoint_limits_keep_the_whole_constant_expression() {
    let program = build("import fortis.http.server { get, PublicApi, HttpLimits }\nconst cap = 256\nclass Routes {\n @get(\"/\", limits: HttpLimits(bodyBytes: cap * 2))\n export PublicApi func get(self) Int { return 1 }\n}\napplication Site { state: Routes\n routes: [Routes.get] }\n");
    assert_eq!(program.http.as_ref().unwrap().routes[0].body_bytes, Some(512));
}

#[test]
fn proved_local_path_literals_construct_the_private_kit_value() {
    use fortis_mir::{ExprKind, StmtKind, Const};
    let program = build("import fortis.http.server { LocalPath }\nfunc f() LocalPath => \"/value\"\nfunc raw() LocalPath => \"\"\"/value\"\"\"\n");
    for name in ["function f", "function raw"] {
        let f = program.functions.iter().find(|f| f.label == name).unwrap();
        let StmtKind::Return(Some(value)) = &f.body.as_ref().unwrap().stmts[0].kind else { panic!("{:?}", f.body) };
        let ExprKind::Construct { fields, .. } = &value.kind else { panic!("{value:?}") };
        assert_eq!(fields[0].0, "value");
        assert!(matches!(&fields[0].1.kind, ExprKind::Const(Const::Str(s)) if s == "/value"));
    }
}

#[test]
fn secret_schema_preserves_inner_scalar_bounds() {
    let program = build("import fortis.host { Secret }\nimport fortis.web.forms { Form }\nclass Entry { password: Secret[String<scalars: 2..4>]? }\nfunc f(form: Form[Entry]) {}\n");
    let f = program.functions.iter().find(|f| f.label == "function f").unwrap();
    let ty = &f.locals[f.params[0].local as usize].ty;
    let got = fortis_mir::web::schema(&program, ty).unwrap();
    assert_eq!(got, fortis_diag::Json::parse(r#"[{"name":"password","optional":true,"kind":"secret","lo":"2","hi":"4"}]"#).unwrap());
}

#[test]
fn endpoint_limits_share_the_checked_constant_value() {
    for row in fortis_testkit::read_cases("http/limits_extraction.json") {
        let program = build(row.input.as_str().unwrap());
        let route = &program.http.as_ref().unwrap().routes[0];
        let expected = row.expect.as_arr().unwrap();
        assert_eq!(route.body_bytes.map(|n| n as i64), expected[0].as_i64(), "{} body", row.name);
        assert_eq!(route.timeout_ns.map(|n| n as i64), expected[1].as_i64(), "{} timeout", row.name);
        let rate = expected[2].as_arr().map(|v| (v[0].as_i64().unwrap() as u32, v[1].as_i64().unwrap() as u64));
        assert_eq!(route.rate, rate, "{} rate", row.name);
        if let Some(file) = expected.get(3) { assert_eq!(route.file_bytes.map(|n| n as i64), file.as_i64(), "{} file", row.name); }
    }
}
