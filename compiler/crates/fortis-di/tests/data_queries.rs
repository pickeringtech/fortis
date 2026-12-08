//! The exact same named-predicate combinations are accepted by both head elaborators.
use fortis_testkit::Json;
fn check(input:&Json,expected:&Json){
    let source=input.get("source").unwrap().as_str().unwrap();
    let (models,p)=fortis_di::models::analyse(source);assert!(p.is_empty(),"{p:?}");
    let (calls,problems)=fortis_di::models::where_calls(source,&models);
    let wanted=expected.get("codes").unwrap().as_arr().unwrap().iter().map(|v|v.as_str().unwrap()).collect::<Vec<_>>();
    assert_eq!(problems.iter().map(|p|p.code).collect::<Vec<_>>(),wanted,"{source}");
    if wanted.is_empty(){
        assert_eq!(calls.len(),1,"{source}");
        assert_eq!(calls[0].fields,expected.get("fields").unwrap().as_arr().unwrap().iter().map(|v|v.as_i64().unwrap() as usize).collect::<Vec<_>>());
        let e=fortis_di::models::elaborate(source);
        assert!(e.problems.is_empty());
        assert!(fortis_syntax::parse_module(&e.text).is_ok(),"{}",e.text);
        assert!(!e.intrinsics.is_empty());
    }
}
fortis_testkit::case_tests!("data/queries.json",check;empty,one,several,reversed,optional,unknown,positional,duplicate);
