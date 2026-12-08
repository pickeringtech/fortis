//! A proved LocalPath literal may materialise its private field, never an arbitrary expression.
use fortis_mir::{ExprKind, StmtKind, Const};
#[test]
fn private_local_path_construction_requires_the_exact_literal_proof() {
    std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let lib = fortis_mir::build::LibIndex::load(&root);
        let original = fortis_mir::build_source("import fortis.http.server { LocalPath }\nfunc path() LocalPath => \"/ok\"\n", "local.ft", &lib).unwrap();
        assert!(fortis_validate::validate(&original).is_empty());
        for bad in ["//evil", "/bad path", "/%zz", "/\u{85}", "/\\evil"] {
            let mut program = original.clone();
            let f = program.functions.iter_mut().find(|f| f.label == "function path").unwrap();
            let StmtKind::Return(Some(value)) = &mut f.body.as_mut().unwrap().stmts[0].kind else { panic!() };
            let ExprKind::Construct { fields, .. } = &mut value.kind else { panic!() };
            fields[0].1.kind = ExprKind::Const(Const::Str(bad.into()));
            assert!(fortis_validate::validate(&program).iter().any(|v| v.check == "C1.class"), "{bad:?}");
        }
        let mut program = original.clone();
        let f = program.functions.iter_mut().find(|f| f.label == "function path").unwrap();
        let StmtKind::Return(Some(value)) = &mut f.body.as_mut().unwrap().stmts[0].kind else { panic!() };
        let ExprKind::Construct { fields, .. } = &mut value.kind else { panic!() };
        fields[0].0 = "other".into();
        assert!(fortis_validate::validate(&program).iter().any(|v| v.check == "C1.class"));
        let mut program = original;
        program.types.iter_mut().find(|d| d.name == "LocalPath").unwrap().module = "user.module".into();
        assert!(fortis_validate::validate(&program).iter().any(|v| v.check == "C1.class"));
    }).unwrap().join().unwrap();
}
