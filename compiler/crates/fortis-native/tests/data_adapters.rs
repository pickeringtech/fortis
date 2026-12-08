#![cfg(feature = "data")]
use fortis_native::{data, test_capabilities::Supplied};
use fortis_testkit::Json;
fn text<'a>(j: &'a Json, k: &str) -> &'a str { j.get(k).unwrap().as_str().unwrap() }
#[test]
fn canonical_values_cross_the_typed_boundary() {
    for row in fortis_testkit::read_cases("data/values.json") {
        let v = &row.input;
        if v.get("scenario").is_some() { continue; }
        let supplied = Supplied::new(&["FileSystem"],42).unwrap();
        let database = data::open(&supplied.file_system(),"values.db").unwrap();
        let db = database.connect().unwrap();
        data::execute(&db,&format!("CREATE TABLE items(value {}) STRICT",text(v,"storage")),&[]).unwrap();
        let insert = format!("/*fortis.data {{\"params\":[\"{}\"]}}*/ INSERT INTO items VALUES (?)",text(v,"type"));
        let result = data::execute(&db,&insert,&[text(v,"value").into()]);
        if row.expect.get("error").is_some() {
            let f = result.unwrap_err();
            assert_eq!(f.code,"data.bad_row");
            assert_eq!(f.text("column"),text(&row.expect,"column"));
            assert_eq!(f.text("message"),text(&row.expect,"message"));
        } else {
            assert_eq!(result.unwrap(),1);
            let select = format!("/*fortis.data {{\"columns\":[\"{}\"]}}*/ SELECT value FROM items",text(v,"type"));
            assert_eq!(data::query(&db,&select,&[]).unwrap(),vec![format!("{{\"value\":{}}}",text(&row.expect,"value"))],"{}",row.name);
        }
    }
}
#[test]
fn transactions_roll_back_on_drop_and_report_busy_and_conflict() {
    let supplied = Supplied::new(&["FileSystem"],42).unwrap();
    let database = data::open(&supplied.file_system(),"tx.db").unwrap();
    let db = database.connect().unwrap();
    data::execute(&db,"CREATE TABLE items(id INTEGER PRIMARY KEY) STRICT",&[]).unwrap();
    fn fail_with_tx(_tx: data::Tx) -> Result<(), &'static str> { Err("primary") }
    for i in 1..=3 {
        let tx = db.transaction().unwrap();
        data::execute(&tx,"INSERT INTO items VALUES (?)",&[i.to_string()]).unwrap();
        assert_eq!(data::query(&db,"SELECT id FROM items",&[]).unwrap_err().code,"data.busy");
        match i { 1 => tx.commit().unwrap(), 2 => tx.rollback(), _ => assert_eq!(fail_with_tx(tx), Err("primary")) }
    }
    assert_eq!(data::query(&db,"SELECT id FROM items",&[]).unwrap(),vec!["{\"id\":1}"]);
    assert_eq!(data::execute(&db,"INSERT INTO items VALUES (1)",&[]).unwrap_err().code,"data.conflict");
    assert_eq!(data::open(&supplied.file_system(),"../escape.db").unwrap_err().code,"fs.outside_root");
}
#[test]
fn external_rollback_has_no_spurious_cleanup_report() {
    let output = fortis_testkit::process::output_within(std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact","cleanup_probe","--nocapture"])
        .env("FORTIS_DATA_CLEANUP_PROBE","1"), std::time::Duration::from_secs(30));
    assert!(output.status.success(),"{}",String::from_utf8_lossy(&output.stderr));
    let stderr = String::from_utf8(output.stderr).unwrap();
    let records: Vec<_> = stderr.lines().filter_map(|s| Json::parse(s).ok()).collect();
    assert!(records.is_empty(),"{stderr}");
}
#[test]
fn cleanup_probe() {
    if std::env::var_os("FORTIS_DATA_CLEANUP_PROBE").is_none() { return; }
    let supplied = Supplied::new(&["FileSystem"],42).unwrap();
    let db = data::open(&supplied.file_system(),"fault.db").unwrap().connect().unwrap();
    let tx = db.transaction().unwrap();
    // Fault injection confined to the private test boundary, not an application raw SQL path.
    data::execute(&tx,"-- test-only engine fault\nROLLBACK",&[]).unwrap();
    let primary = tx.commit().unwrap_err();
    assert_eq!(primary.code,"data.unavailable");
    assert!(primary.payload.iter().any(|(k,v)| *k == "message" && fortis_native::Show::show(v) == "transaction aborted by SQLite"));
    assert_eq!(data::query(&db,"SELECT 1 AS n",&[]).unwrap(),vec!["{\"n\":1}"]);
    fortis_native::records::flush();
    fortis_runtime::output::flush();
}
#[test]
fn a_database_can_be_a_shared_state_field() {
    #[derive(PartialEq)]
    struct State { database: data::Database }
    let supplied = Supplied::new(&["FileSystem"],42).unwrap();
    let state = std::sync::Arc::new(State { database: data::open(&supplied.file_system(),"state.db").unwrap() });
    assert!(state == state.clone());
    assert_eq!(fortis_native::Show::show(&state.database),"Database()");
    let worker = state.clone();
    std::thread::spawn(move || {
        let db = worker.database.connect().unwrap();
        db.transaction().unwrap().commit().unwrap();
    }).join().unwrap();
    assert!(state.database.reachable());
}

#[test]
fn statement_failure_payloads() {
    for row in fortis_testkit::read_cases("data/values.json") {
        let v = &row.input;
        if v.get("scenario").and_then(Json::as_str) != Some("statement_failure") { continue; }
        let supplied = Supplied::new(&["FileSystem"],42).unwrap();
        let db = data::open(&supplied.file_system(),"failure.db").unwrap().connect().unwrap();
        for sql in v.get("setup").unwrap().as_arr().unwrap() { data::execute(&db,sql.as_str().unwrap(),&[]).unwrap(); }
        let f = if text(v,"operation") == "query" { data::query(&db,text(v,"statement"),&[]).unwrap_err() }
            else { data::execute(&db,text(v,"statement"),&[]).unwrap_err() };
        let bad = text(&row.expect,"error") == "BadRow";
        assert_eq!(f.code,if bad { "data.bad_row" } else { "data.unavailable" },"{}",row.name);
        assert_eq!(f.payload.len(),if bad { 2 } else { 1 });
        assert_eq!(f.text("message"),text(&row.expect,"message"));
        if bad { assert!(f.payload.iter().any(|(k,v)| *k == "column" && matches!(v,fortis_native::failure::Dyn::Str(s) if s == text(&row.expect,"column"))),"{}",row.name); }
    }
}
#[test]
fn path_and_open_failures_keep_their_payloads() {
    use fortis_native::{host::Path, failure::Dyn};
    let supplied = Supplied::new(&["FileSystem"],42).unwrap();
    let files = supplied.file_system();
    for path in ["../escape.db","/absolute.db","",":memory:","\0"] {
        let f = data::open(&files,path).unwrap_err();
        let outside = path.starts_with("../") || path.starts_with('/');
        let expected = if outside { files.read_text(&Path::parse(path).unwrap()).unwrap_err() }
            else if path != ":memory:" { Path::parse(path).unwrap_err() }
            else { fortis_native::failure::Failure::new("path.invalid", "").with("text", Dyn::Str(path.into())) };
        assert_eq!(f.code,expected.code);
        assert_eq!(f.payload.len(),1);
        let field = if outside { "path" } else { "text" };
        assert!(f.payload.iter().any(|(k,v)| *k == field && matches!(v,Dyn::Str(s) if s == path)));
    }
    files.write_all(&Path::parse("invalid.db").unwrap(),"not a database").unwrap();
    for path in [".","invalid.db"] {
        let f = data::open(&files,path).unwrap_err();
        assert_eq!(f.code,"data.unavailable");
        assert_eq!(f.payload.len(),1);
        assert_eq!(f.payload[0].0,"message");
        assert_eq!(f.text("message"),if path == "." { "unable to open database file" } else { "file is not a database" });
    }
}

#[test]
fn declared_connection_without_host_handle_is_unavailable() {
    struct Probe;
    impl data::Connection for Probe {}
    for error in [data::execute(&Probe, "SELECT 1", &[]).unwrap_err(),
                  data::query(&Probe, "SELECT 1", &[]).unwrap_err()] {
        assert_eq!(error.code, "data.unavailable");
        assert_eq!(error.text("message"), "connection has no database adapter");
    }
}

#[test]
fn stored_integer_codec_payload() {
    for row in fortis_testkit::read_cases("data/values.json") {
        if let Some(message) = row.expect.get("codec_message").and_then(Json::as_str) {
            let error = fortis_native::codec::from_text::<i8>(text(&row.input,"value"), &fortis_native::codec::Refine::NONE, "test").unwrap_err();
            assert_eq!(error.code, "codec.invalid");
            assert_eq!(error.text("detail"), message);
        }
    }
}
