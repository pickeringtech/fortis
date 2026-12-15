//! Data failures are declared types, including at the intrinsic boundary.
use fortis_mir::{build::LibIndex, TypeKind};

#[test]
fn kit_error_metadata_is_linkable() {
    std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn(|| {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let library = LibIndex::load(&root);
        let program = fortis_mir::build_library_module(&root, "data", &library).unwrap();
        // the five failures, and the five classes of sqlite blocks with their members (Platform 5.1; X-1406)
        let mut classes: Vec<&str> = program.types.iter().filter(|t| !matches!(t.kind, TypeKind::Error { .. })).map(|t| t.name.as_str()).collect();
        classes.sort();
        assert_eq!(classes, ["Change", "ChangeReturning", "Query", "RawChange", "RawQuery"]);
        assert_eq!(program.types.len(), 10);
        let functions: Vec<&str> = program.functions.iter().map(|f| f.name.as_str()).collect();
        let helpers = ["decodeRows", "decodeFirst", "counted"];
        assert!(functions.iter().all(|f| classes.iter().any(|c| f.contains(&format!("method {c}."))) || helpers.iter().any(|h| f.ends_with(&format!("function {h}")))), "{functions:?}");
        assert_eq!(functions.len(), 11);
        for (name, suffix) in [("Busy", "busy"), ("Conflict", "conflict"), ("Unavailable", "unavailable"), ("BadRow", "bad_row"), ("MigrationMismatch", "migration_mismatch")] {
            let ty = program.types.iter().find(|t| t.name == name).unwrap();
            assert_eq!(ty.module, "fortis.data");
            assert_eq!(program.failure_identity(name), "");
            let TypeKind::Error { code, payload, message } = &ty.kind else { panic!("expected error") };
            assert_eq!(code, &format!("data.{suffix}"));
            assert_eq!(payload.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(),
                if name == "MigrationMismatch" { vec![] } else if name == "BadRow" { vec!["column", "message"] } else { vec!["message"] });
            assert_eq!(message, if name == "MigrationMismatch" { "" } else if name == "BadRow" { "${column}: ${message}" } else { "${message}" });
        }
    }).unwrap().join().unwrap();
}

#[test]
fn constructed_kit_error_keeps_its_module_and_intrinsic_identity() {
    std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn(|| {
        let program = fortis_mir::build_source(r#"
import fortis.data { BadRow }
try func example() { fail BadRow(column: "value", message: "invalid row") }
"#, "unit.ft", &LibIndex::default()).unwrap();
        let ty = program.type_def("BadRow").unwrap();
        assert_eq!(ty.module, "fortis.data");
        assert_eq!(program.failure_identity("BadRow"), "");
    }).unwrap().join().unwrap();
}
