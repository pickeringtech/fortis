//! Shared SQLite cases, also read by tests/python/data_runtime/test_values.py.
#![forbid(unsafe_code)]
use fortis_runtime::data::{DataError, Database, Db, ErrorKind};
use fortis_testkit::Json;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let p = std::env::temp_dir().join(format!(
            "fortis-data-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&p).unwrap();
        // the path the FileSystem adapter would give Database::open: resolved, since the adapter reaches it through
        // no link (macOS's temporary directory is below /var, a link to /private/var; D-2227)
        Self(p.canonicalize().unwrap())
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn text<'a>(j: &'a Json, key: &str) -> &'a str {
    j.get(key).and_then(Json::as_str).unwrap()
}
fn stmt(sql: &str, params: &[&str], columns: &[&str]) -> String {
    format!(
        "/*fortis.data {}*/ {sql}",
        Json::obj([
            ("params", Json::strs(params.iter().copied())),
            ("columns", Json::strs(columns.iter().copied()))
        ])
        .to_line()
    )
}
fn error<T: std::fmt::Debug>(
    expected: &Json,
    result: Result<T, DataError>,
    kind: ErrorKind,
    column: &str,
) {
    let e = result.unwrap_err();
    assert_eq!(e.kind, kind, "{e:?}");
    if expected.get("message").is_some() {
        payload(&e, expected);
    }
    if kind != ErrorKind::BadRow || column == "STRICT" {
        assert!(e.detail.contains(column), "{e:?}");
    }
    if kind == ErrorKind::BadRow && !column.is_empty() && column != "STRICT" {
        assert_eq!(e.column, column);
    }
}
fn payload(e: &DataError, expected: &Json) {
    assert_eq!(format!("{:?}", e.kind), text(expected, "error"));
    assert_eq!(e.column, text(expected, "column"));
    assert_eq!(e.detail, text(expected, "message"));
}
fn check(input: &Json, expected: &Json) {
    if input.get("scenario").and_then(Json::as_str) == Some("engine_error") {
        let code = text(input, "code").parse::<i32>().unwrap();
        let e = DataError::from(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            Some(text(input, "message").into()),
        ));
        assert_eq!(format!("{:?}", e.kind), text(expected, "error"));
        assert_eq!(e.column, text(expected, "column"));
        assert_eq!(e.detail, text(expected, "message"));
        return;
    }
    let dir = Temp::new();
    if input.get("scenario").and_then(Json::as_str) == Some("open_failure") {
        std::fs::write(dir.0.join("invalid.db"), "not a database").unwrap();
        payload(
            &Database::open(dir.0.join(text(input, "path"))).unwrap_err(),
            expected,
        );
        return;
    }
    if input.get("scenario").and_then(Json::as_str) == Some("replacement") {
        #[cfg(not(unix))]
        if !matches!(text(input, "replacement"), "missing" | "directory") {
            eprintln!("skipped SQLite replacement {}: requires Unix links or FIFOs (X-1241)", text(input, "replacement"));
            return;
        }
        let inside = dir.0.join("inside");
        std::fs::create_dir(&inside).unwrap();
        let path = inside.join("test.db");
        let database = Database::open(&path).unwrap();
        drop(database.connect().unwrap());
        let outside = dir.0.join("outside");
        std::fs::create_dir(&outside).unwrap();
        let target = outside.join("test.db");
        std::fs::write(&target, "untouched").unwrap();
        if !matches!(text(input, "replacement"), "wal_symlink" | "shm_symlink") {
            std::fs::remove_file(&path).unwrap();
        }
        match text(input, "replacement") {
            "wal_symlink" | "shm_symlink" => {
                #[cfg(unix)]
                {
                let side = &text(input, "replacement")[..3];
                std::os::unix::fs::symlink(&target, inside.join(format!("test.db-{side}"))).unwrap();
                }
            }
            "missing" => (),
            #[cfg(unix)]
            "symlink" => std::os::unix::fs::symlink(&target, &path).unwrap(),
            "directory" => std::fs::create_dir(&path).unwrap(),
            "fifo" => {
                assert!(std::process::Command::new("mkfifo")
                    .arg(&path)
                    .status()
                    .unwrap()
                    .success());
            }
            "parent_symlink" => {
                #[cfg(unix)]
                {
                std::fs::rename(&inside, dir.0.join("old")).unwrap();
                std::os::unix::fs::symlink(&outside, &inside).unwrap();
                }
            }
            _ => unreachable!(),
        }
        payload(&database.connect().unwrap_err(), expected);
        assert!(!database.reachable());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "untouched");
        if text(input, "replacement") == "missing" {
            assert!(!path.exists());
        }
        return;
    }
    let database = Database::open(dir.0.join("test.db")).unwrap();
    let db = database.connect().unwrap();
    if input.get("scenario").and_then(Json::as_str) == Some("statement_failure") {
        for sql in input.get("setup").unwrap().as_arr().unwrap() {
            db.execute(sql.as_str().unwrap(), &[]).unwrap();
        }
        let e = if text(input, "operation") == "query" {
            db.query(text(input, "statement"), &[]).unwrap_err()
        } else {
            db.execute(text(input, "statement"), &[]).unwrap_err()
        };
        assert_eq!(format!("{:?}", e.kind), text(expected, "error"));
        assert_eq!(e.column, text(expected, "column"));
        assert_eq!(e.detail, text(expected, "message"));
        return;
    }
    if input.get("scenario").and_then(Json::as_str) == Some("transaction_abort") {
        db.execute(
            "CREATE TABLE items(id INTEGER PRIMARY KEY, value TEXT NOT NULL) STRICT",
            &[],
        )
        .unwrap();
        let mut sql = if text(input, "cause") == "trigger" {
            db.execute("CREATE TRIGGER stop BEFORE INSERT ON items WHEN NEW.id=1 BEGIN SELECT RAISE(ROLLBACK, 'hostile rollback'); END", &[]).unwrap();
            "INSERT INTO items VALUES(1, 'tea')".to_string()
        } else {
            let pages = db.query("PRAGMA page_count", &[]).unwrap();
            let pages = Json::parse(&pages[0]).unwrap();
            let pages = pages.get("page_count").unwrap().to_line();
            db.query(&format!("PRAGMA max_page_count={pages}"), &[])
                .unwrap();
            "INSERT INTO items VALUES(1, hex(zeroblob(100000)))".to_string()
        };
        let mut tx = db.begin().unwrap();
        tx.execute("INSERT INTO items VALUES(0, 'before')", &[])
            .unwrap();
        let primary = if text(input, "operation") == "query" {
            sql.push_str(" RETURNING id,value");
            tx.query(&sql, &[]).unwrap_err()
        } else {
            tx.execute(&sql, &[]).unwrap_err()
        };
        payload(&primary, expected);
        let later = DataError {
            kind: ErrorKind::Unavailable,
            column: String::new(),
            detail: text(expected, "later_message").into(),
        };
        assert_eq!(
            tx.execute("INSERT INTO items VALUES(2, 'after')", &[])
                .unwrap_err(),
            later
        );
        assert_eq!(tx.query("SELECT * FROM items", &[]).unwrap_err(), later);
        assert_eq!(db.begin().unwrap_err().kind, ErrorKind::Busy);
        match text(input, "cleanup") {
            "commit" => assert_eq!(tx.commit().unwrap_err(), later),
            "rollback" => tx.rollback().unwrap(),
            _ => tx.abandon(),
        }
        assert!(tx.take_cleanup_errors().is_empty());
        assert_eq!(
            tx.query("SELECT 1", &[]).unwrap_err().detail,
            "Tx has been consumed"
        );
        assert!(db.query("SELECT * FROM items", &[]).unwrap().is_empty());
        db.begin().unwrap().rollback().unwrap();
        return;
    }
    if let Some(name) = input.get("scenario").and_then(Json::as_str) {
        scenario(name, &database, &db, expected);
        return;
    }
    db.execute(
        &format!(
            "CREATE TABLE items(value {}) STRICT",
            text(input, "storage")
        ),
        &[],
    )
    .unwrap();
    let sql = stmt("INSERT INTO items VALUES (?)", &[text(input, "type")], &[]);
    let result = db.execute(&sql, &[text(input, "value").into()]);
    if expected.get("error").is_some() {
        let e = result.unwrap_err();
        assert_eq!(e.kind, ErrorKind::BadRow);
        assert_eq!(e.column, text(expected, "column"));
        assert_eq!(e.detail, text(expected, "message"));
    } else {
        assert_eq!(result.unwrap(), 1);
        let rows = db
            .query(
                &stmt("SELECT value FROM items", &[], &[text(input, "type")]),
                &[],
            )
            .unwrap();
        assert_eq!(
            rows,
            vec![format!("{{\"value\":{}}}", text(expected, "value"))]
        );
    }
}
fn scenario(name: &str, database: &Database, db: &Db, expected: &Json) {
    let create =
        "CREATE TABLE IF NOT EXISTS items(id INTEGER PRIMARY KEY, value TEXT NOT NULL) STRICT";
    db.execute(create, &[]).unwrap();
    match name {
        "transaction_commit" | "transaction_rollback" | "transaction_abandon" => {
            let mut tx = db.begin().unwrap();
            tx.execute("INSERT INTO items VALUES (1, ?)", &["\"tea\"".into()])
                .unwrap();
            assert_eq!(
                tx.query("SELECT value FROM items", &[]).unwrap(),
                vec!["{\"value\":\"tea\"}"]
            );
            match name {
                "transaction_commit" => tx.commit().unwrap(),
                "transaction_rollback" => tx.rollback().unwrap(),
                _ => (),
            }
            drop(tx);
            assert_eq!(
                db.query("SELECT * FROM items", &[]).unwrap().len(),
                usize::from(name == "transaction_commit")
            );
        }
        "generated_key" => {
            assert_eq!(
                db.query(
                    "INSERT INTO items(value) VALUES (?) RETURNING id,value",
                    &["\"tea\"".into()]
                )
                .unwrap(),
                vec!["{\"id\":1,\"value\":\"tea\"}"]
            );
        }
        "live_db_busy" => {
            let mut tx = db.begin().unwrap();
            error(expected, db.query("SELECT 1", &[]), ErrorKind::Busy, "");
            error(expected, db.execute(create, &[]), ErrorKind::Busy, "");
            assert_eq!(db.begin().err().unwrap().kind, ErrorKind::Busy);
            tx.rollback().unwrap();
            assert_eq!(db.query("SELECT 1 AS n", &[]).unwrap(), vec!["{\"n\":1}"]);
        }
        "writer_busy" => {
            let other = database.connect().unwrap();
            let mut tx = db.begin().unwrap();
            let start = std::time::Instant::now();
            payload(&other.begin().unwrap_err(), expected);
            assert!(start.elapsed().as_secs_f64() >= 4.5);
            assert!(other.query("SELECT * FROM items", &[]).unwrap().is_empty());
            tx.rollback().unwrap();
            other.begin().unwrap().rollback().unwrap();
        }
        "schema_mismatch" => {
            db.execute(create, &[]).unwrap();
            error(
                expected,
                db.execute(&create.replace("value TEXT", "value INTEGER"), &[]),
                ErrorKind::BadRow,
                "value",
            );
            assert!(db.query("SELECT * FROM items", &[]).unwrap().is_empty());
        }
        "schema_check_mismatch" => error(
            expected,
            db.execute(
                &create.replace(
                    "value TEXT NOT NULL",
                    "value TEXT NOT NULL CHECK(value IN ('a'))",
                ),
                &[],
            ),
            ErrorKind::BadRow,
            "value",
        ),
        "strict_required" => error(
            expected,
            db.execute("CREATE TABLE loose(value TEXT)", &[]),
            ErrorKind::BadRow,
            "STRICT",
        ),
        "conflict" => {
            db.execute("INSERT INTO items VALUES (1, ?)", &["\"tea\"".into()])
                .unwrap();
            error(
                expected,
                db.execute("INSERT INTO items VALUES (1, ?)", &["\"tea\"".into()]),
                ErrorKind::Conflict,
                "",
            );
        }
        "foreign_key_conflict" => {
            db.execute(
                "CREATE TABLE child(id INTEGER REFERENCES items(id)) STRICT",
                &[],
            )
            .unwrap();
            error(
                expected,
                db.execute("INSERT INTO child VALUES (99)", &[]),
                ErrorKind::Conflict,
                "",
            );
        }
        "bad_row_bool" => error(
            expected,
            db.query(&stmt("SELECT 2 AS active", &[], &["Bool"]), &[]),
            ErrorKind::BadRow,
            "active",
        ),
        "bad_row_blob" => error(
            expected,
            db.query("SELECT x'80' AS value", &[]),
            ErrorKind::BadRow,
            "value",
        ),
        "connection_hardening" => {
            for connection in [db, &database.connect().unwrap()] {
                assert_eq!(
                    connection.query("PRAGMA cell_size_check", &[]).unwrap(),
                    vec!["{\"cell_size_check\":1}"]
                );
                assert_eq!(
                    connection.query("PRAGMA trusted_schema", &[]).unwrap(),
                    vec!["{\"trusted_schema\":0}"]
                );
                connection
                    .execute("PRAGMA writable_schema=ON", &[])
                    .unwrap();
                assert!(connection
                    .execute("DELETE FROM sqlite_schema", &[])
                    .is_err());
                assert!(connection
                    .query("SELECT * FROM items", &[])
                    .unwrap()
                    .is_empty());
            }
        }
        "wal" => {
            assert_eq!(
                db.query("PRAGMA journal_mode", &[]).unwrap(),
                vec!["{\"journal_mode\":\"wal\"}"]
            );
            assert_eq!(
                db.query("PRAGMA busy_timeout", &[]).unwrap(),
                vec!["{\"timeout\":5000}"]
            );
        }
        "reachable" => assert!(database.reachable()),
        "closed_tx" => {
            let mut tx = db.begin().unwrap();
            tx.rollback().unwrap();
            error(
                expected,
                tx.query("SELECT 1", &[]),
                ErrorKind::Unavailable,
                "",
            );
        }
        "commit_failure" => {
            db.execute("CREATE TABLE child(id INTEGER REFERENCES items(id) DEFERRABLE INITIALLY DEFERRED) STRICT",&[]).unwrap();
            let mut tx = db.begin().unwrap();
            tx.execute("INSERT INTO child VALUES (99)", &[]).unwrap();
            error(expected, tx.commit(), ErrorKind::Conflict, "");
            assert!(db.query("SELECT * FROM child", &[]).unwrap().is_empty());
        }
        _ => panic!("unknown scenario {name}"),
    }
}

fortis_testkit::case_tests!("data/values.json", check;
    create_table_over_view,
    stored_text_in_int,
    stored_blob_in_string,
    stored_invalid_utf8,
    replaced_missing,
    replaced_symlink,
    replaced_directory,
    replaced_fifo,
    replaced_parent_symlink,
    replaced_wal_symlink,
    replaced_shm_symlink,
    stored_int8_overflow,
    int_min,
    int_max,
    int8_min,
    int8_max,
    int16_min,
    int16_max,
    int32_min,
    int32_max,
    int64_min,
    int64_max,
    uint8_min,
    uint8_max,
    uint16_min,
    uint16_max,
    uint32_min,
    uint32_max,
    uint64_min,
    uint64_max,
    float,
    float_negative_zero,
    generated_key,
    optional_present,
    optional_sized,
    optional_nominal,
    optional_refined,
    optional_enum,
    optional_enum_null,
    nominal_string,
    nominal_bool,
    nominal_float,
    optional_string_present,
    float_infinity,
    float_negative_infinity,
    bool_true,
    bool_false,
    string,
    hostile_string,
    string_nan,
    nominal_integer,
    refined_integer,
    refined_string,
    enum_variant,
    optional_int,
    optional_float,
    optional_bool,
    optional_string,
    nan,
    uint64_overflow,
    integer_underflow,
    bad_bool,
    bad_string,
    required_null,
    transaction_commit,
    transaction_rollback,
    transaction_abandon,
    live_db_busy,
    writer_busy,
    schema_mismatch,
    schema_check_mismatch,
    strict_required,
    conflict,
    foreign_key_conflict,
    bad_row_bool,
    bad_row_blob,
    wal,
    reachable,
    closed_tx,
    commit_failure,
    classify_error,
    classify_perm,
    classify_abort,
    classify_busy,
    classify_locked,
    classify_nomem,
    classify_readonly,
    classify_ioerr,
    classify_corrupt,
    classify_full,
    classify_cantopen,
    classify_notadb,
    classify_ioerr_read,
    classify_constraint,
    classify_constraint_check,
    classify_constraint_notnull,
    classify_constraint_primarykey,
    classify_constraint_unique,
    classify_constraint_foreignkey,
    classify_constraint_rowid,
    classify_constraint_datatype,
    classify_mismatch,
    column_contains_colon,
    column_empty,
    column_notnull,
    column_check,
    column_datatype,
    engine_readonly,
    engine_invalid_sql,
    column_invalid_utf8,
    open_directory,
    open_not_database,
    transaction_abort_trigger_query_rollback,
    transaction_abort_trigger_query_abandon,
    transaction_abort_trigger_query_commit,
    transaction_abort_trigger_execute_rollback,
    transaction_abort_trigger_execute_abandon,
    transaction_abort_trigger_execute_commit,
    transaction_abort_full_execute_rollback,
    transaction_abort_full_execute_abandon,
    transaction_abort_full_execute_commit,
    connection_hardening,
    classify_code_0,
    classify_code_2,
    classify_code_9,
    classify_code_12,
    classify_code_15,
    classify_code_16,
    classify_code_17,
    classify_code_18,
    classify_code_21,
    classify_code_22,
    classify_code_23,
    classify_code_24,
    classify_code_25,
    classify_code_27,
    classify_code_28,
    classify_code_255,
    classify_code_511,
    untrusted_schema
);

#[test]
fn database_is_shared_and_reopening_keeps_committed_rows() {
    fn shareable<T: Send + Sync>() {}
    shareable::<Database>();
    let dir = Temp::new();
    let path = dir.0.join("test.db");
    let database = Database::open(&path).unwrap();
    database
        .connect()
        .unwrap()
        .execute("CREATE TABLE items(id INTEGER PRIMARY KEY) STRICT", &[])
        .unwrap();
    let threads: Vec<_> = (0..4)
        .map(|worker| {
            let database = database.clone();
            std::thread::spawn(move || {
                let db = database.connect().unwrap();
                for i in 0..5 {
                    let mut tx = db.begin().unwrap();
                    tx.execute(
                        "INSERT INTO items VALUES (?)",
                        &[(worker * 5 + i).to_string()],
                    )
                    .unwrap();
                    tx.commit().unwrap();
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(
        Database::open(&path)
            .unwrap()
            .connect()
            .unwrap()
            .query("SELECT count(*) AS n FROM items", &[])
            .unwrap(),
        vec!["{\"n\":20}"]
    );
    std::fs::rename(&path, dir.0.join("moved.db")).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(!database.reachable());
}
