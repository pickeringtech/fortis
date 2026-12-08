#![cfg(feature = "data")]
use fortis_mir::Program;
use fortis_vm::{intrinsics, machine::Vm, value::{Value, display}};
use fortis_testkit::Json;
struct Supplied { args: Vec<(String, Value)>, _folder: fortis_runtime::test_capabilities::Folder }
impl Supplied {
    fn new(_: &[(String,String)], _: u64) -> std::io::Result<Self> {
        let folder = fortis_runtime::test_capabilities::Folder::new()?;
        let files = Value::Cap(fortis_vm::sync::Rc::new(fortis_vm::value::CapVal { kind: "fileSystem".into(), state: fortis_vm::sync::RefCell::new(Default::default()) }));
        if let Value::Cap(c) = &files { c.state.borrow_mut().insert("root".into(), Value::str(&folder.path().to_string_lossy())); }
        Ok(Self { args: vec![("files".into(),files)], _folder: folder })
    }
}
fn text<'a>(j: &'a Json, k: &str) -> &'a str { j.get(k).unwrap().as_str().unwrap() }
fn call(vm: &mut Vm, name: &str, args: Vec<Value>) -> Value { intrinsics::call(vm, name, args).unwrap() }
fn statement(vm: &mut Vm, name: &str, conn: &Value, sql: &str, params: &[&str]) -> Value {
    call(vm, name, vec![conn.clone(), Value::str(sql), Value::list(params.iter().map(|s| Value::str(s)).collect())])
}
#[test]
fn canonical_values_cross_the_intrinsic_boundary() {
    let program = Program::default();
    let mut vm = Vm::new(&program, "data.ft");
    for row in fortis_testkit::read_cases("data/values.json") {
        let v = &row.input;
        if v.get("scenario").is_some() { continue; }
        let supplied = Supplied::new(&[("files".into(), "FileSystem".into())], 42).unwrap();
        let files = supplied.args[0].1.clone();
        let database = call(&mut vm, "Sqlite.open", vec![files, Value::str("test.db")]);
        let db = call(&mut vm, "Database.connect", vec![database]);
        let create = format!("CREATE TABLE items(value {}) STRICT", text(v,"storage"));
        assert_eq!(display(&statement(&mut vm, "fortis.data.execute", &db, &create, &[])), "0");
        let insert = format!("/*fortis.data {{\"params\":[\"{}\"]}}*/ INSERT INTO items VALUES (?)", text(v,"type"));
        let result = statement(&mut vm, "fortis.data.execute", &db, &insert, &[text(v,"value")]);
        if row.expect.get("error").is_some() {
            let Value::Failure(f) = result else { panic!("{}: {result:?}",row.name) };
            assert_eq!(&*f.borrow().code, "data.bad_row");
            assert!(f.borrow().payload.iter().any(|(k,v)| &**k == "message" && display(v) == text(&row.expect,"message")));
            assert!(f.borrow().payload.iter().any(|(k,v)| &**k == "column" && display(v) == text(&row.expect,"column")));
        } else {
            assert_eq!(display(&result), "1", "{}",row.name);
            let select = format!("/*fortis.data {{\"columns\":[\"{}\"]}}*/ SELECT value FROM items", text(v,"type"));
            let rows = statement(&mut vm, "fortis.data.query", &db, &select, &[]);
            assert_eq!(display(&rows), format!("[{{\"value\":{}}}]",text(&row.expect,"value")), "{}",row.name);
        }
        if let Some(message) = row.expect.get("codec_message").and_then(Json::as_str) {
            let error = vm.decode_param(&fortis_types::types::named("Int8"), text(v,"value"), false).unwrap().unwrap_err();
            assert_eq!(error.0, "codec.invalid");
            assert_eq!(error.1, message);
        }
        drop(db);
    }
}
#[test]
fn transactions_change_rows_only_on_commit() {
    let program = Program::default();
    let mut vm = Vm::new(&program, "data.ft");
    let supplied = Supplied::new(&[("files".into(),"FileSystem".into())],42).unwrap();
    let database = call(&mut vm,"Sqlite.open",vec![supplied.args[0].1.clone(),Value::str("tx.db")]);
    let db = call(&mut vm,"Database.connect",vec![database]);
    statement(&mut vm,"fortis.data.execute",&db,"CREATE TABLE items(id INTEGER PRIMARY KEY) STRICT",&[]);
    for (i, end) in ["Tx.commit", "Tx.rollback", "Tx.abandon"].iter().enumerate() {
        let tx = call(&mut vm,"Db.transaction",vec![db.clone()]);
        assert_eq!(display(&statement(&mut vm,"fortis.data.execute",&tx,"INSERT INTO items VALUES (?)",&[&(i+1).to_string()])),"1");
        let busy = statement(&mut vm,"fortis.data.query",&db,"SELECT id FROM items",&[]);
        assert_eq!(display(&busy),"Failure(data.busy)");
        if *end == "Tx.abandon" { vm.destroy(tx).unwrap(); }
        else { call(&mut vm,end,vec![tx]); }
    }
    assert_eq!(display(&statement(&mut vm,"fortis.data.query",&db,"SELECT id FROM items",&[])),"[{\"id\":1}]");
    let conflict = statement(&mut vm,"fortis.data.execute",&db,"INSERT INTO items VALUES (1)",&[]);
    let Value::Failure(f) = conflict else { panic!("expected Conflict") };
    assert_eq!(&*f.borrow().code,"data.conflict");
    assert!(f.borrow().payload.iter().any(|(k,_)| &**k == "message"));
}
#[test]
fn external_rollback_has_no_spurious_cleanup_report() {
    let program = Program::default();
    let mut vm = Vm::new(&program,"data.ft");
    let supplied = Supplied::new(&[],42).unwrap();
    let database = call(&mut vm,"Sqlite.open",vec![supplied.args[0].1.clone(),Value::str("fault.db")]);
    let db = call(&mut vm,"Database.connect",vec![database]);
    let tx = call(&mut vm,"Db.transaction",vec![db.clone()]);
    // Internal engine fault injection: end the transaction without changing the host handle's state.
    statement(&mut vm,"fortis.data.execute",&tx,"-- test-only engine fault\nROLLBACK",&[]);
    let primary = call(&mut vm,"Tx.commit",vec![tx]);
    let Value::Failure(f) = primary else { panic!("expected commit failure") };
    assert!(f.borrow().payload.iter().any(|(k,v)| &**k == "message" && display(v) == "transaction aborted by SQLite"));
    assert!(vm.failure_lines.is_empty());
    assert_eq!(display(&statement(&mut vm,"fortis.data.query",&db,"SELECT 1 AS n",&[])),"[{\"n\":1}]");
}

#[test]
fn statement_failure_payloads() {
    let program = Program::default();
    let mut vm = Vm::new(&program,"data.ft");
    for row in fortis_testkit::read_cases("data/values.json") {
        let v = &row.input;
        if v.get("scenario").and_then(Json::as_str) != Some("statement_failure") { continue; }
        let supplied = Supplied::new(&[],42).unwrap();
        let database = call(&mut vm,"Sqlite.open",vec![supplied.args[0].1.clone(),Value::str("failure.db")]);
        let db = call(&mut vm,"Database.connect",vec![database]);
        for sql in v.get("setup").unwrap().as_arr().unwrap() {
            assert!(!matches!(statement(&mut vm,"fortis.data.execute",&db,sql.as_str().unwrap(),&[]),Value::Failure(_)));
        }
        let f = statement(&mut vm,&format!("fortis.data.{}",text(v,"operation")),&db,text(v,"statement"),&[]);
        let Value::Failure(f) = f else { panic!("{}",row.name) };
        let f = f.borrow();
        let bad = text(&row.expect,"error") == "BadRow";
        assert_eq!(&*f.code,if bad { "data.bad_row" } else { "data.unavailable" },"{}",row.name);
        assert_eq!(f.payload.len(),if bad { 2 } else { 1 });
        assert!(f.payload.iter().any(|(k,v)| &**k == "message" && display(v) == text(&row.expect,"message")));
        if bad { assert!(f.payload.iter().any(|(k,v)| &**k == "column" && display(v) == text(&row.expect,"column")),"{}",row.name); }
    }
}
#[test]
fn path_and_open_failures_keep_their_payloads() {
    let program = Program::default();
    let mut vm = Vm::new(&program,"data.ft");
    let supplied = Supplied::new(&[],42).unwrap();
    for path in ["../escape.db","/absolute.db","",":memory:","\0"] {
        let f = call(&mut vm,"Sqlite.open",vec![supplied.args[0].1.clone(),Value::str(path)]);
        let Value::Failure(f) = f else { panic!("expected path failure") };
        let f = f.borrow();
        let outside = path.starts_with("../") || path.starts_with('/');
        assert_eq!(&*f.code,if outside { "fs.outside_root" } else { "path.invalid" });
        assert_eq!(f.payload.len(),1);
        assert_eq!(&*f.payload[0].0,if outside { "path" } else { "text" });
        assert_eq!(display(&f.payload[0].1),path);
    }
    std::fs::write(supplied._folder.path().join("invalid.db"),"not a database").unwrap();
    for path in [".","invalid.db"] {
        let f = call(&mut vm,"Sqlite.open",vec![supplied.args[0].1.clone(),Value::str(path)]);
        let Value::Failure(f) = f else { panic!("expected engine failure") };
        assert_eq!(&*f.borrow().code,"data.unavailable");
        assert_eq!(f.borrow().payload.len(),1);
        assert_eq!(&*f.borrow().payload[0].0,"message");
        assert_eq!(display(&f.borrow().payload[0].1),if path == "." { "unable to open database file" } else { "file is not a database" });
    }
    #[cfg(unix)] {
        let outside = fortis_runtime::test_capabilities::Folder::new().unwrap();
        std::os::unix::fs::symlink(outside.path(),supplied._folder.path().join("escape")).unwrap();
        let f = call(&mut vm,"Sqlite.open",vec![supplied.args[0].1.clone(),Value::str("escape/data.db")]);
        let Value::Failure(f) = f else { panic!("expected symlink refusal") };
        assert_eq!(&*f.borrow().code,"fs.outside_root");
        assert_eq!(display(&f.borrow().payload[0].1),"escape/data.db");
    }
}

#[test]
fn declared_connection_without_host_handle_is_unavailable() {
    let program = Program::default();
    let mut vm = Vm::new(&program, "data.ft");
    for operation in ["fortis.data.execute", "fortis.data.query"] {
        let result = statement(&mut vm, operation, &Value::Void, "SELECT 1", &[]);
        let Value::Failure(f) = result else { panic!("expected declared failure") };
        assert_eq!(&*f.borrow().code, "data.unavailable");
        assert_eq!(display(&f.borrow().payload[0].1), "connection has no database adapter");
    }
}
