//! Runtime disposal must follow ownership through every aggregate, without consuming loans.
use fortis_mir::Program;
use fortis_vm::{machine::Vm, sync::Rc, value::{shared, EnumVal, FailureVal, Obj, OrderedMap, RecordVal, TupleVal, Value}};

fn failure() -> Value {
    Value::Failure(shared(FailureVal {
        identity: "Bad".into(), code: "probe.bad".into(), payload: vec![], origin: "failer".into(), module: "".into(), line: 0,
        message: "".into(), cause: None, annotations: vec![],
    }))
}

#[test]
fn completed_aggregates_report_each_owned_failure_once() {
    let mut map = OrderedMap::default();
    map.entries.push((Value::str("key"), failure()));
    let values = vec![
        failure(),
        Value::Success(Rc::new(failure())),
        Value::Present(Rc::new(failure())),
        Value::Obj(shared(Obj::new("Wrapped".into(), vec![("result".into(), failure())]))),
        Value::Enum(Rc::new(EnumVal { ty: "Wrapped".into(), variant: "Item".into(), fields: vec![("result".into(), failure())] })),
        Value::Record(shared(RecordVal::from(vec![("result".into(), failure())]))),
        Value::Tuple(Rc::new(TupleVal::from(vec![failure()]))),
        Value::list(vec![failure()]),
        Value::Array(shared(vec![failure()])),
        Value::Map(shared(map)),
    ];
    let program = Program::default();
    for value in values {
        let mut vm = Vm::new(&program, "consumer.ft");
        vm.consume_task_result(value, "abandoned", None).unwrap();
        assert_eq!(vm.reports.len(), 1, "{:?}", vm.reports);
        assert!(vm.reports[0].iter().any(|(k,v)| k == "reported_by" && v == "abandoned"));
    }
}

#[test]
fn completed_tuple_and_record_skip_their_borrowed_parts() {
    let program = Program::default();
    for value in [
        Value::Tuple(Rc::new(TupleVal::new(vec![failure(), failure()], Some(Rc::from([true, false]))))),
        Value::Record(shared(RecordVal::new(vec![("borrowed".into(), failure()), ("owned".into(), failure())], Some(Rc::from([true, false]))))),
    ] {
        let mut vm = Vm::new(&program, "consumer.ft");
        vm.consume_task_result(value, "supervisor", Some("work#1")).unwrap();
        assert_eq!(vm.reports.len(), 1);
        assert!(vm.reports[0].iter().any(|(k,v)| k == "task" && v == "work#1"));
        assert!(vm.failure_lines[0].replace(' ', "").contains("\"task\":\"work#1\""));
    }
}

#[test]
fn ordinary_destruction_does_not_report_an_explicitly_consumed_failure() {
    let program = Program::default();
    let mut vm = Vm::new(&program, "consumer.ft");
    vm.destroy(failure()).unwrap();
    assert!(vm.reports.is_empty());
}
