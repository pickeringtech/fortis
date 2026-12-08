//! Private calls are supplied as typed IR until model elaboration is available.
use fortis_lower::{gen::{FnGen, Want}, Audit};
use fortis_mir::{build::Fb, *};
use fortis_types::types::{named, named_args};
use std::collections::HashMap;

#[test]
fn private_statements_and_parameters_reach_typed_runtime_calls() {
    for row in fortis_testkit::read_cases("data/values.json") {
        if row.input.get("scenario").is_some() { continue; }
        let value = row.input.get("value").unwrap().as_str().unwrap();
        let hint = row.input.get("type").unwrap().as_str().unwrap();
        for (op, sql, result) in [
            ("execute", format!("/*fortis.data {{\"params\":[\"{hint}\"]}}*/ INSERT INTO items VALUES (?)"), named("Int")),
            ("query", format!("/*fortis.data {{\"columns\":[\"{hint}\"]}}*/ SELECT value FROM items"), named_args("List",vec![named("String")]))
        ] {
            let ty = named_args("Outcome",vec![result]);
            let p = Program::default();
            let mut fb = Fb::new("function unit","main",ty.clone(),false);
            let conn = fb.add_local("conn",named("Db"),false,LocalKind::Param);
            fb.params.push(Param { local: conn, name: "conn".into(),mode: Mode::Read,default:None });
            let f = fb.finish(1,None,vec![],Effects::default(),None,None);
            let mut audit = Audit::default();
            let names = HashMap::new();
            let mut g = FnGen::new(&p,&f,&mut audit,&names);
            let literal = |s: &str| Expr::new(ExprKind::Const(Const::Str(s.into())),named("String"),1);
            let params = Expr::new(ExprKind::Call { callee: Callee::Intrinsic("List.of".into()), args: vec![Arg {param:"value".into(),mode:Mode::Owned,value:literal(value)}] },named_args("List",vec![named("String")]),1);
            let args = [Expr::new(ExprKind::Place(Place::local(conn),Use::Read),named("Db"),1),literal(&sql),params].into_iter().enumerate().map(|(i,value)| Arg {param:format!("a{i}"),mode:Mode::Read,value}).collect();
            // line 0, a generated expression: the runtime call's own code, which a program line would wrap in
            // `rt::failure::placed` (D-57.3; tests/failure_origin.rs)
            let expression = Expr::new(ExprKind::Call {callee:Callee::Intrinsic(format!("fortis.data.{op}")),args},ty,0);
            let code = g.expr(&expression,Want::Value);
            assert!(g.errors.is_empty(),"{:?}",g.errors);
            assert!(code.starts_with(&format!("rt::data::{op}(conn,")),"{code}");
            // SQL and canonical text remain separate arguments, even for hostile strings.
            assert!(code.contains(&format!("{sql:?}")),"{code}");
            assert!(code.contains(&format!("{value:?}")),"{code}");
        }
    }
}

#[test]
fn generic_connection_bound_reaches_the_native_runtime() {
    let program = Program::default();
    for name in ["Connection", "fortis.data.Connection"] {
        let bounds = vec![("C".into(), name.into(), vec![])];
        assert_eq!(fortis_lower::types::param_bounds(&program, &bounds, "C"), "rt::data::Connection");
    }
    assert_eq!(fortis_lower::types::param_bounds(&program, &[], "C"), "");
}

#[test]
fn nominal_connection_implementation_gets_a_native_adapter() {
    std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn(|| {
        let program = fortis_mir::build_source(r#"
import fortis.host { Console }
import fortis.data { Connection }
class Probe implements Authority, Connection { source: Shared[Console] }
func retain[C](conn: C) where C implements Connection {}
func main(console: Console) {
  let probe = Probe(source: Shared.create(move console))
  retain(probe)
}
"#, "unit.ft", &fortis_mir::build::LibIndex::default()).unwrap();
        let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: "unit".into(),
            file: "unit.ft".into(), decl_files: vec![], tests: false };
        let code = fortis_lower::lower(&program, &options).unwrap().main_rs;
        assert!(code.contains(&format!("impl rt::data::Connection for {} {{}}", fortis_lower::types::ident("Probe"))), "{code}");
    }).unwrap().join().unwrap();
}
