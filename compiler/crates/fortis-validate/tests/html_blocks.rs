//! HTML elaboration constructs the opaque class in a private kit-scope core function.
use fortis_mir::{build::LibIndex, ExprKind, StmtKind};

fn build(source: &str) -> fortis_mir::Program {
    std::thread::scope(|scope| {
        std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK)
            .spawn_scoped(scope, || {
                let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
                let lib = LibIndex::load(&root);
                let program = fortis_mir::build_source(source, "html.ft", &lib).unwrap();
                fortis_mir::link(program, &fortis_mir::library_program(&root, &lib))
            }).unwrap().join().unwrap()
    })
}

#[test]
fn elaboration_and_widening_validate_but_moving_constructor_outside_kit_does_not() {
    let source = "import fortis.web.ssr { Html, Phrasing, Flow, Body }\nfunc part() Html[Phrasing] => ```html <strong>safe</strong>```\nfunc flow() Html[Flow] => part()\nfunc render() Html[Body] => flow()\n";
    let program = build(source);
    let helpers: Vec<_> = program.functions.iter().filter(|f| f.label.starts_with("#html:")).collect();
    assert_eq!(helpers.len(), 3, "each reached category gets one ordinary private constructor");
    for f in helpers {
        assert_eq!(f.lexical_module(), "fortis.web.ssr");
        assert_eq!(f.params.len(), 1);
        assert!(matches!(&f.body.as_ref().unwrap().stmts[0].kind,
            StmtKind::Return(Some(e)) if matches!(&e.kind, ExprKind::Construct {ty, ..} if ty == "Html")));
    }
    let violations = fortis_validate::validate(&program);
    assert!(violations.is_empty(), "{violations:?}");
    let mut corrupt = program.clone();
    let helper = corrupt.functions.iter_mut().find(|f| f.label.starts_with("#html:")).unwrap();
    helper.module = "main".into();
    assert!(fortis_validate::validate(&corrupt).iter().any(|v| v.check == "C1.class"));
}

#[test]
fn ordinary_private_constructor_is_still_refused() {
    std::thread::scope(|scope| {
        std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK)
            .spawn_scoped(scope, || {
                let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
                let result = fortis_mir::build_source("import fortis.web.ssr { Html, Flow }\nfunc render() Html[Flow] => Html[Flow](content: \"<script>bad</script>\")\n", "html.ft", &LibIndex::load(&root));
                assert!(result.is_err());
            }).unwrap().join().unwrap()
    });
}
