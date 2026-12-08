//! Imported nominal defaults preserve the declaration identity of every constructor.
use fortis_testkit::Json;
fn check(input:&Json,expected:&Json){
 static NEXT:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);
 let dir=std::env::temp_dir().join(format!("fortis-model-imports-{}-{}",std::process::id(),NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed)));
 std::fs::create_dir_all(dir.join("src")).unwrap();
 std::fs::write(dir.join("project.yaml"),"name: shop\nversion: 0.1.0\nroot: rows\nexports: [rows, types, other]\n").unwrap();
 let Json::Obj(files)=input.get("files").unwrap()else{panic!("files")};
 for(name,source)in files {std::fs::write(dir.join("src").join(format!("{name}.ft")),source.as_str().unwrap()).unwrap();}
 let source=input.get("source").unwrap().as_str().unwrap();let file=dir.join("src/rows.ft");std::fs::write(&file,source).unwrap();
 let e=fortis_di::models::elaborate_at(source,Some(&file));
 let actual=e.problems.iter().map(|p|p.code).collect::<Vec<_>>();
 let wanted=expected.get("codes").unwrap().as_arr().unwrap().iter().map(|v|v.as_str().unwrap()).collect::<Vec<_>>();
 std::fs::remove_dir_all(dir).unwrap();
 assert_eq!(actual,wanted,"{source}\n{:?}",e.problems);
}
fortis_testkit::case_tests!("data/imports.json",check;
 nested_nominal,
 nested_nominal_wrong_inner,
 nested_nominal_wrong_raw,
 nested_nominal_alias,
 nested_nominal_constant,
 nested_nominal_constant_hidden_inner,
 nested_nominal_constant_shadowed_inner,
 nested_nominal_constant_wrong_hidden_identity,
 signed_overflow,
 unsigned_negative,
 string_negative,
 string_wrong_measure,
 integer_wrong_measure,
 float_range,
 bool_range,
 qualified_nominal_not_scalar,
 shadowed_scalar_not_builtin,
 qualified_prelude_despite_shadow,
);

#[test]
fn dependencies_use_only_the_resolvers_graph() {
    use std::collections::{BTreeMap, BTreeSet};
    use fortis_di::models::{SourcePackage, with_packages};
    let dir = std::env::temp_dir().join(format!("fortis-model-graph-{}", std::process::id()));
    let dependency = dir.join("packages/hidden@1.0.0");
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::create_dir_all(dependency.join("src")).unwrap();
    std::fs::write(dir.join("project.yaml"), "name: graph\nversion: 1.0.0\nexports: [rows]\ndependencies:\n  hidden: 1.0.0\n").unwrap();
    std::fs::write(dependency.join("project.yaml"), "name: hidden\nversion: 1.0.0\nexports: [types]\n").unwrap();
    let types = dependency.join("src/types.ft");
    std::fs::write(&types, "export type Id = Int32\n").unwrap();
    let source = "import hidden.types { Id }\nmodel Item { table: \"items\"\nkey id: Id\n}\n";
    let file = dir.join("src/rows.ft");
    std::fs::write(&file, source).unwrap();
    let absent = fortis_di::models::elaborate_at(source, Some(&file));
    assert_eq!(absent.problems.iter().map(|p|p.code).collect::<Vec<_>>(), vec!["E-DATA-003"]);
    let package = SourcePackage { dir: dependency, name: "hidden".into(), version: "1.0.0".into(), root: None,
        exports: BTreeSet::from(["types".into()]), dependencies: BTreeMap::new(), modules: BTreeMap::from([("types".into(), types)]) };
    let resolved = with_packages(vec![package], || fortis_di::models::elaborate_at(source, Some(&file)));
    assert!(resolved.problems.is_empty(), "{:?}", resolved.problems);
    std::fs::remove_dir_all(dir).unwrap();
}
