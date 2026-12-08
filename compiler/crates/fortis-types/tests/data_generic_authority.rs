//! Generic connection authority is proven from real interface bounds, never granted by an unknown type.
use fortis_testkit::Json;
use fortis_names::{Libraries,Library};
use fortis_types::{decls::{DeclChecker,Session},typer::Typer};
fn check(input:&Json,expected:&Json){
    let source=input.get("source").unwrap().as_str().unwrap();
    let parsed=fortis_syntax::parse_module(source).unwrap();
    let libs=Libraries{libs:vec![Library::new()]};let session=Session::new(&libs);
    let mut dc=DeclChecker::new(&session,0,"authority.ft","main","");
    dc.load(fortis_syntax::view::N::new(&parsed.root,&parsed.toks),false);dc.check();
    assert!(dc.records.is_empty(),"{:?}",dc.records);
    let sig=dc.table.decls.get("probe").unwrap().sig.clone().unwrap();
    for(name,interface)in &sig.where_{dc.tparam_bounds.entry(name.clone()).or_default().insert(interface.interface_key());}
    let ty=Typer::new(dc);let wanted=expected.get("authority").unwrap().as_bool().unwrap();
    assert_eq!(ty.is_authority(&sig.params[0].1),wanted,"{source}");
    assert_eq!(!ty.authority_params(&sig).is_empty(),wanted,"{source}");
    let keys = expected.get("receiver").map(|v|v.as_arr().unwrap().iter().map(|v|v.as_str().unwrap().to_string()).collect())
        .unwrap_or_else(||if wanted {std::collections::BTreeSet::from(["T".to_string()])}else{Default::default()});
    assert_eq!(ty.receiver_authorities(&sig.params[0].1),keys,"{source}");
    assert_eq!(ty.receiver_authority_keys(&sig.params[0].1),keys,"{source}");
    assert_eq!(ty.authority_keys(&sig),if wanted{keys}else{Default::default()},"{source}");
}
fortis_testkit::case_tests!("data/generic_authority.json",check;direct_bound,connection_bound,transitive_bound,unbounded,unrelated_bound,fake_authority,fake_connection,fake_transitive,shared_bound,receiver_connection,receiver_several,receiver_shared,receiver_nested_shared,receiver_aggregate,receiver_mixed,receiver_unbounded);
