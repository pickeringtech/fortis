//! PostgreSQL for `fortis.data` (X-1407): fortis-runtime's client against the shared tables (tests/cases/data:
//! `postgres_url.json`, `postgres_errors.json`, `postgres_values.json`, `postgres_split.json`, `migration_files.json`),
//! which the interpreter's client passes too, and, when `FORTIS_POSTGRES_URL` names a server, the engine itself: each
//! test in a database of its own, made and dropped by the test. The URL's user needs CREATEDB; the test touches
//! nothing else. Without the variable those tests say loudly that they did not run.
//!
//! `FORTIS_POSTGRES_TLS=1` adds the TLS tests, for a server at the same address that serves TLS with the repository's
//! test certificate (tests/fixtures/tls/server.pem, for 127.0.0.1 and localhost).
#![cfg(feature = "postgres")]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use fortis_diag::Json;
use fortis_runtime::data::postgres::{self, cell_text, classify, param_text, parse_url};
use fortis_runtime::data::{postgres_split, select_migrations, DataError, Database, Engine, ErrorKind};

fn s(j: &Json) -> &str {
    j.as_str().unwrap_or_else(|| panic!("expected a string: {j:?}"))
}

fn kind_name(kind: ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Busy => "Busy",
        ErrorKind::Conflict => "Conflict",
        ErrorKind::BadRow => "BadRow",
        ErrorKind::Unavailable => "Unavailable",
        ErrorKind::MigrationMismatch => "MigrationMismatch",
        ErrorKind::NotAllowed => "NotAllowed",
        ErrorKind::Unreachable => "Unreachable",
    }
}

// ---- the shared tables, with no server ----------------------------------------------------------------------------

#[test]
fn urls_read_as_the_table_says() {
    for row in fortis_testkit::read_cases("data/postgres_url.json") {
        let got = parse_url(s(&row.input));
        match row.expect.get("failure") {
            Some(message) => {
                let e = got.err().unwrap_or_else(|| panic!("{}: expected a failure", row.name));
                assert_eq!((e.kind, e.detail.as_str()), (ErrorKind::Unavailable, s(message)), "{}", row.name);
            }
            None => {
                let t = got.unwrap_or_else(|e| panic!("{}: {e}", row.name));
                let e = &row.expect;
                assert_eq!(t.user, s(e.get("user").unwrap()), "{}", row.name);
                assert_eq!(t.password.as_deref(), e.get("password").and_then(Json::as_str), "{}", row.name);
                assert_eq!(t.host, s(e.get("host").unwrap()), "{}", row.name);
                assert_eq!(i64::from(t.port), e.get("port").and_then(Json::as_i64).unwrap(), "{}", row.name);
                assert_eq!(t.database, s(e.get("database").unwrap()), "{}", row.name);
                assert_eq!(t.tls, e.get("tls").and_then(Json::as_bool).unwrap(), "{}", row.name);
            }
        }
    }
}

#[test]
fn sqlstates_select_the_kit_failure_the_table_gives() {
    for row in fortis_testkit::read_cases("data/postgres_errors.json") {
        let (kind, message) = classify(s(&row.input));
        let expect = row.expect.as_arr().unwrap();
        assert_eq!((kind_name(kind), message), (s(&expect[0]), s(&expect[1])), "{}", row.name);
    }
}

#[test]
fn values_bind_and_read_as_the_table_says() {
    for row in fortis_testkit::read_cases("data/postgres_values.json") {
        let i = &row.input;
        let hint = s(i.get("hint").unwrap());
        let got: Result<Option<String>, DataError> = if let Some(p) = i.get("param") {
            param_text(s(p), hint)
        } else {
            let cell = i.get("cell").and_then(Json::as_str);
            let oid = i.get("oid").and_then(Json::as_i64).unwrap() as u32;
            cell_text(cell.map(str::as_bytes), oid, hint, s(i.get("column").unwrap())).map(Some)
        };
        let e = &row.expect;
        if let Some(f) = e.get("failure").and_then(Json::as_arr) {
            let err = got.err().unwrap_or_else(|| panic!("{}: expected a failure", row.name));
            assert_eq!((kind_name(err.kind), err.column.as_str(), err.detail.as_str()), (s(&f[0]), s(&f[1]), s(&f[2])), "{}", row.name);
        } else if e.get("null").is_some() {
            assert_eq!(got.unwrap_or_else(|e| panic!("{}: {e}", row.name)), None, "{}", row.name);
        } else {
            assert_eq!(got.unwrap_or_else(|e| panic!("{}: {e}", row.name)).as_deref(), e.get("text").and_then(Json::as_str), "{}", row.name);
        }
    }
}

#[test]
fn migration_files_split_as_the_table_says() {
    for row in fortis_testkit::read_cases("data/postgres_split.json") {
        let got = postgres_split::split(1, s(&row.input));
        match row.expect.get("refused") {
            Some(message) => assert_eq!(got, Err(s(message).to_string()), "{}", row.name),
            None => {
                let want: Vec<String> = row.expect.as_arr().unwrap().iter().map(|x| s(x).to_string()).collect();
                assert_eq!(got, Ok(want), "{}", row.name);
            }
        }
    }
}

#[test]
fn migration_files_are_chosen_per_engine_as_the_table_says() {
    for row in fortis_testkit::read_cases("data/migration_files.json") {
        let names: Vec<String> = row.input.get("names").and_then(Json::as_arr).unwrap().iter().map(|x| s(x).to_string()).collect();
        let engine = if s(row.input.get("engine").unwrap()) == "postgres" { Engine::Postgres } else { Engine::Sqlite };
        let got = select_migrations(&names, engine);
        match &row.expect {
            Json::Str(m) if m == "mismatch" => assert_eq!(got, Err(()), "{}", row.name),
            Json::Arr(pairs) => {
                let want: Vec<(String, String)> = pairs.iter().map(|p| { let p = p.as_arr().unwrap(); (s(&p[0]).to_string(), s(&p[1]).to_string()) }).collect();
                assert_eq!(got, Ok(want), "{}", row.name);
            }
            other => panic!("{}: {other:?}", row.name),
        }
    }
}

/// A statement pair runs the text for the connection's engine; an empty PostgreSQL text is a storage name too long
/// for PostgreSQL, and an empty SQLite one a statement for PostgreSQL alone (P-D5).
#[test]
fn a_statement_pair_is_chosen_by_engine() {
    assert_eq!(Engine::Sqlite.choose("a", "b").unwrap(), "a");
    assert_eq!(Engine::Postgres.choose("a", "b").unwrap(), "b");
    assert_eq!(Engine::Postgres.choose("a", "").unwrap_err().detail, "name longer than PostgreSQL's 63 bytes");
    assert_eq!(Engine::Sqlite.choose("", "b").unwrap_err().detail, "statement for PostgreSQL on a SQLite database");
    assert_eq!((Engine::Sqlite.system(), Engine::Postgres.system()), ("sqlite", "postgresql"));
}

/// A host outside the `Network`'s list, or any but loopback for a test's, is refused before anything is looked up,
/// and the refusal names the host, never the rest of the URL (P-D15).
#[test]
fn the_network_decides_before_anything_is_looked_up() {
    let hosts = fortis_runtime::egress::Hosts::narrow::<&str>(None, &["db.internal.example"]).unwrap();
    let e = Database::postgres("postgres://ann:secret@db.other.example/x", 10, None, Some(&hosts), false).unwrap_err();
    assert_eq!((e.kind, e.detail.as_str()), (ErrorKind::NotAllowed, "db.other.example"));
    let e = Database::postgres("postgres://ann:secret@db.internal.example/x", 10, None, None, true).unwrap_err();
    assert_eq!((e.kind, e.detail.as_str()), (ErrorKind::Unreachable, "db.internal.example"));
    let e = Database::postgres("postgres://ann:secret@db.internal.example/x", 0, None, Some(&hosts), false).unwrap_err();
    assert_eq!(e.detail, "poolSize must be between 1 and 64");
    let e = Database::postgres("postgres://ann@localhost/x", 10, Some("not pem"), None, false).unwrap_err();
    assert_eq!(e.detail, "the certificates are not valid PEM certificates");
}

/// A config for `url` whose resolver is a table (no network), and the hosts it was asked for.
fn resolved(url: &str, hosts: Option<&[&str]>, loopback: bool, answer: Option<Vec<&'static str>>) -> (postgres::Config, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let hosts = hosts.map(|h| fortis_runtime::egress::Hosts::narrow::<&str>(None, h).unwrap());
    let mut config = postgres::Config::new(url, 1, None, hosts.as_ref(), loopback).unwrap();
    let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = asked.clone();
    config.resolver = Some(std::sync::Arc::new(move |host: &str, port: u16| {
        seen.lock().unwrap().push(host.to_string());
        let answer = answer.clone().unwrap_or_else(|| panic!("{host} was looked up"));
        Ok(answer.iter().map(|a| std::net::SocketAddr::new(a.parse().unwrap(), port)).collect())
    }));
    (config, asked)
}

fn texts(found: &[std::net::SocketAddr]) -> Vec<String> {
    found.iter().map(|a| a.ip().to_string()).collect()
}

/// The server's host is looked up and judged by the connect function the HTTP client uses (Platform 2.2, X-1420;
/// Grok's review of NET, 4): a narrowed `Network` never reaches a listed name's link-local or metadata address. Each
/// name is this test's own, since the record of first answers is the process's.
#[test]
fn a_listed_name_never_reaches_a_metadata_address() {
    let (config, asked) = resolved("postgres://app@pg-metadata.example/app?sslmode=disable", Some(&["pg-metadata.example"]), false,
        Some(vec!["169.254.169.254", "64:ff9b::a9fe:a9fe", "fd00:ec2::254", "100.100.100.200"]));
    let e = config.addresses(&postgres::Until::within(Duration::from_secs(10))).unwrap_err();
    assert_eq!((e.kind, e.detail.as_str()), (ErrorKind::NotAllowed, "pg-metadata.example"));
    let e = config.connect().unwrap_err();
    assert_eq!((e.kind, e.detail.as_str()), (ErrorKind::NotAllowed, "pg-metadata.example"));
    assert_eq!(*asked.lock().unwrap(), vec!["pg-metadata.example", "pg-metadata.example"]);
}

/// The addresses a connection is raced over are those of one lookup, checked.
#[test]
fn a_listed_name_keeps_only_its_usable_addresses() {
    let (config, asked) = resolved("postgres://app@pg-mixed.example:5433/app?sslmode=disable", Some(&["pg-mixed.example"]), false,
        Some(vec!["169.254.169.254", "127.0.0.1", "fd00:ec2::254", "::1"]));
    let found = config.addresses(&postgres::Until::within(Duration::from_secs(10))).unwrap();
    assert_eq!(texts(&found), vec!["127.0.0.1", "::1"]);
    assert!(found.iter().all(|a| a.port() == 5433));
    assert_eq!(*asked.lock().unwrap(), vec!["pg-mixed.example"]);
    let (open, _) = resolved("postgres://app@pg-open.example/app?sslmode=disable", None, false, Some(vec!["169.254.169.254", "203.0.113.10"]));
    assert_eq!(texts(&open.addresses(&postgres::Until::within(Duration::from_secs(10))).unwrap()), vec!["169.254.169.254", "203.0.113.10"]);
}

/// `localhost.` is the loopback name `localhost`: a test's `Network` reaches it, and it is never looked up.
#[test]
fn localhost_with_a_final_dot_is_loopback_without_a_lookup() {
    let (config, asked) = resolved("postgres://app@localhost./app?sslmode=disable", None, true, None);
    assert_eq!(texts(&config.addresses(&postgres::Until::within(Duration::from_secs(10))).unwrap()), vec!["127.0.0.1", "::1"]);
    assert!(asked.lock().unwrap().is_empty());
}

/// Nothing listens: the open fails `Unavailable` with the fixed message, within the connection's limit.
#[test]
fn a_server_that_cannot_be_reached_is_unavailable() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let begun = Instant::now();
    let e = Database::postgres(&format!("postgres://ann:pw@127.0.0.1:{port}/x?sslmode=disable"), 10, None, None, false).unwrap_err();
    assert_eq!((e.kind, e.detail.as_str()), (ErrorKind::Unavailable, "database unavailable"));
    assert!(begun.elapsed() < postgres::CONNECT_TIMEOUT);
}

// ---- the engine, against a server ---------------------------------------------------------------------------------

/// The server's URL, or None after saying loudly that the test did not run.
fn server(test: &str) -> Option<String> {
    match std::env::var("FORTIS_POSTGRES_URL") {
        Ok(url) if !url.is_empty() => Some(url),
        _ => {
            eprintln!("SKIPPED {test}: no PostgreSQL server: set FORTIS_POSTGRES_URL");
            None
        }
    }
}

fn encode(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn url_for(admin: &str, database: &str, tls: bool) -> String {
    let t = parse_url(admin).unwrap();
    let host = if t.host.contains(':') { format!("[{}]", t.host) } else { t.host.clone() };
    let password = t.password.as_deref().map(|p| format!(":{}", encode(p))).unwrap_or_default();
    let mode = if tls { "verify-full" } else { "disable" };
    format!("postgres://{}{password}@{host}:{}/{}?sslmode={mode}", encode(&t.user), t.port, encode(database))
}

/// A database of the test's own, dropped when the test ends.
struct Fresh {
    admin: Database,
    name: String,
    url: String,
}

static MADE: AtomicUsize = AtomicUsize::new(0);

impl Fresh {
    fn new(admin_url: &str) -> Fresh {
        let admin = Database::postgres(admin_url, 2, None, None, false).expect("connect to FORTIS_POSTGRES_URL");
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().subsec_nanos();
        let name = format!("fortis_rt_{}_{}_{nonce:08x}", std::process::id(), MADE.fetch_add(1, Ordering::SeqCst));
        admin.connect().unwrap().execute(&format!("CREATE DATABASE {name}"), &[]).expect("CREATE DATABASE (the URL's user needs CREATEDB)");
        let url = url_for(admin_url, &name, false);
        Fresh { admin, name, url }
    }
    fn open(&self, size: usize) -> Database {
        Database::postgres(&self.url, size, None, None, false).unwrap()
    }
}

impl Drop for Fresh {
    fn drop(&mut self) {
        if let Ok(db) = self.admin.connect() {
            let _ = db.execute(&format!("DROP DATABASE IF EXISTS {} WITH (FORCE)", self.name), &[]);
        }
    }
}

fn err<T: std::fmt::Debug>(r: Result<T, DataError>) -> (ErrorKind, String, String) {
    let e = r.unwrap_err();
    (e.kind, e.column, e.detail)
}

const ITEMS: &str = r#"/*fortis.data {"params":[],"columns":[]}*/ CREATE TABLE IF NOT EXISTS "items" ("id" bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, "name" text COLLATE "C" NOT NULL UNIQUE, "stock" bigint NOT NULL DEFAULT 0 CHECK ("stock" >= 0), "price" double precision, "ok" boolean NOT NULL DEFAULT FALSE)"#;
const INSERT: &str = r#"/*fortis.data {"params":["String","Int","Float?","Bool"],"columns":[]}*/ INSERT INTO "items" ("name", "stock", "price", "ok") VALUES ($1, $2, $3, $4)"#;
const SELECT: &str = r#"/*fortis.data {"params":["Int"],"columns":["Int","String","Int","Float?","Bool"]}*/ SELECT "id" AS "id", "name" AS "name", "stock" AS "stock", "price" AS "price", "ok" AS "ok" FROM "items" ORDER BY "name" COLLATE "C" LIMIT CASE WHEN $1 < 0 THEN NULL ELSE $1 END"#;

#[test]
fn rows_round_trip_with_hints_and_affected_counts() {
    let Some(admin) = server("rows_round_trip_with_hints_and_affected_counts") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(4);
    assert_eq!(database.engine(), Engine::Postgres);
    assert!(database.reachable());
    let db = database.connect().unwrap();
    assert_eq!(db.engine(), Engine::Postgres);
    assert_eq!(db.execute(ITEMS, &[]).unwrap(), 0);
    assert_eq!(db.execute(ITEMS, &[]).unwrap(), 0, "an equal table is accepted");
    for (name, stock, price, ok) in [("tea", "4", "1.5", "true"), ("Éclair", "0", "null", "false"), ("apple", "9223372036854775807", "\"Infinity\"", "true"), ("zero", "1", "-0.0", "false")] {
        assert_eq!(db.execute(INSERT, &[format!("\"{name}\""), stock.into(), price.into(), ok.into()]).unwrap(), 1);
    }
    let rows = db.query(SELECT, &["-1".into()]).unwrap();
    assert_eq!(rows, vec![
        r#"{"id":3,"name":"apple","stock":9223372036854775807,"price":"Infinity","ok":true}"#,
        r#"{"id":1,"name":"tea","stock":4,"price":1.5,"ok":true}"#,
        r#"{"id":4,"name":"zero","stock":1,"price":0.0,"ok":false}"#,
        r#"{"id":2,"name":"Éclair","stock":0,"price":null,"ok":false}"#,
    ], "code-point order, negative zero read back as zero");
    assert_eq!(db.query(SELECT, &["1".into()]).unwrap().len(), 1);
    let update = r#"/*fortis.data {"params":["Bool"],"columns":[]}*/ UPDATE "items" SET "ok" = $1"#;
    assert_eq!(db.execute_for("UPDATE ignored", update, &["true".into()]).unwrap(), 4);
    assert_eq!(db.query("SELECT 1 AS ready", &[]).unwrap(), vec![r#"{"ready":1}"#]);
}

#[test]
fn engine_refusals_are_the_kit_failures_with_fixed_messages() {
    let Some(admin) = server("engine_refusals_are_the_kit_failures_with_fixed_messages") else { return };
    let fresh = Fresh::new(&admin);
    let db = fresh.open(2).connect().unwrap();
    db.execute(ITEMS, &[]).unwrap();
    db.execute(INSERT, &["\"tea\"".into(), "1".into(), "null".into(), "true".into()]).unwrap();
    let insert = |name: &str, stock: &str| db.execute(INSERT, &[name.into(), stock.into(), "null".into(), "true".into()]);
    assert_eq!(err(insert("\"tea\"", "1")), (ErrorKind::Conflict, String::new(), "UNIQUE constraint failed".into()));
    assert_eq!(err(insert("\"cake\"", "-1")), (ErrorKind::BadRow, String::new(), "CHECK constraint failed".into()));
    assert_eq!(err(insert("\"a\\u0000b\"", "1")), (ErrorKind::BadRow, String::new(), "invalid String value for PostgreSQL".into()));
    assert_eq!(err(db.execute(r#"/*fortis.data {"params":["String"],"columns":[]}*/ INSERT INTO "items" ("name", "stock", "ok") VALUES ($1, NULL, TRUE)"#, &["\"x\"".into()])),
               (ErrorKind::BadRow, String::new(), "NOT NULL constraint failed".into()));
    assert_eq!(err(db.query("SELECT 1 / 0 AS n", &[])), (ErrorKind::BadRow, String::new(), "value does not fit its column".into()));
    assert_eq!(err(db.query("SELECT * FROM missing_table", &[])), (ErrorKind::Unavailable, String::new(), "database unavailable".into()));
    assert_eq!(err(db.execute("BEGIN", &[])).2, "transaction control is an intrinsic, not a statement");
    assert_eq!(err(db.execute("START TRANSACTION", &[])).2, "transaction control is an intrinsic, not a statement");
    assert_eq!(err(db.query_for("SELECT 1 AS n", "", &[])).2, "name longer than PostgreSQL's 63 bytes");
    assert_eq!(err(db.query(r#"/*fortis.data {"params":[],"columns":["Int"]}*/ SELECT 'x'::text AS n"#, &[])), (ErrorKind::BadRow, "n".into(), "invalid PostgreSQL storage value for Int".into()));
    // the connection is still usable after each refusal
    assert_eq!(db.query("SELECT 2 AS n", &[]).unwrap(), vec![r#"{"n":2}"#]);
}

#[test]
fn a_failed_statement_leaves_the_transaction_as_it_was() {
    let Some(admin) = server("a_failed_statement_leaves_the_transaction_as_it_was") else { return };
    let fresh = Fresh::new(&admin);
    let db = fresh.open(2).connect().unwrap();
    db.execute(ITEMS, &[]).unwrap();
    let insert = |c: &dyn Fn(&str, &[String]) -> Result<usize, DataError>, name: &str| c(INSERT, &[format!("\"{name}\""), "1".into(), "null".into(), "true".into()]);
    let mut tx = db.begin().unwrap();
    assert_eq!(err(db.query("SELECT 1 AS n", &[])), (ErrorKind::Busy, String::new(), "Db has a live Tx".into()));
    insert(&|s, p| tx.execute(s, p), "tea").unwrap();
    assert_eq!(err(insert(&|s, p| tx.execute(s, p), "tea")).0, ErrorKind::Conflict);
    insert(&|s, p| tx.execute(s, p), "cake").unwrap();
    assert_eq!(tx.execute(ITEMS, &[]).unwrap(), 0, "createTable inside a transaction");
    tx.commit().unwrap();
    assert_eq!(db.query("SELECT count(*) AS n FROM items", &[]).unwrap(), vec![r#"{"n":2}"#]);
    let mut tx = db.begin().unwrap();
    insert(&|s, p| tx.execute(s, p), "pie").unwrap();
    tx.rollback().unwrap();
    assert_eq!(err(tx.commit()).2, "Tx has been consumed");
    drop(tx);
    let tx = db.begin().unwrap();
    insert(&|s, p| tx.execute(s, p), "bun").unwrap();
    drop(tx); // abandoned: rolled back
    assert_eq!(db.query("SELECT count(*) AS n FROM items", &[]).unwrap(), vec![r#"{"n":2}"#]);
}

/// Serialisable transactions: of two that read, check and write the same row, one fails `Busy` (P-Q2).
#[test]
fn concurrent_read_check_write_cannot_lose_an_update() {
    let Some(admin) = server("concurrent_read_check_write_cannot_lose_an_update") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(4);
    let setup = database.connect().unwrap();
    setup.execute(ITEMS, &[]).unwrap();
    setup.execute(INSERT, &["\"tea\"".into(), "1".into(), "null".into(), "true".into()]).unwrap();
    let (a, b) = (database.connect().unwrap(), database.connect().unwrap());
    let (mut ta, mut tb) = (a.begin().unwrap(), b.begin().unwrap());
    let read = r#"/*fortis.data {"params":[],"columns":["Int"]}*/ SELECT "stock" AS "stock" FROM "items" WHERE "name" = 'tea'"#;
    let take = r#"UPDATE "items" SET "stock" = "stock" - 1 WHERE "name" = 'tea'"#;
    assert_eq!(ta.query(read, &[]).unwrap(), vec![r#"{"stock":1}"#]);
    assert_eq!(tb.query(read, &[]).unwrap(), vec![r#"{"stock":1}"#]);
    ta.execute(take, &[]).unwrap();
    ta.commit().unwrap();
    let second = tb.execute(take, &[]).and_then(|_| tb.commit());
    assert_eq!(err(second), (ErrorKind::Busy, String::new(), "database is busy".into()));
    assert_eq!(setup.query(read, &[]).unwrap(), vec![r#"{"stock":0}"#]);
}

/// `createTable` compares the existing table with the model's, through PostgreSQL's own description of both (P-D12).
#[test]
fn create_table_refuses_a_table_that_differs() {
    let Some(admin) = server("create_table_refuses_a_table_that_differs") else { return };
    let fresh = Fresh::new(&admin);
    let db = fresh.open(2).connect().unwrap();
    db.execute(r#"CREATE TABLE "items" ("id" bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, "name" text NOT NULL UNIQUE, "stock" bigint NOT NULL DEFAULT 0 CHECK ("stock" >= 0), "price" double precision, "ok" boolean NOT NULL DEFAULT FALSE)"#, &[]).unwrap();
    assert_eq!(err(db.execute(ITEMS, &[])), (ErrorKind::BadRow, "name".into(), "schema mismatch".into()), "the collation differs");
    db.execute(r#"CREATE TABLE "other" ("id" integer PRIMARY KEY)"#, &[]).unwrap();
    assert_eq!(err(db.execute(r#"CREATE TABLE IF NOT EXISTS "other" ("id" bigint PRIMARY KEY)"#, &[])), (ErrorKind::BadRow, "id".into(), "schema mismatch".into()));
    db.execute(r#"CREATE TABLE "checked" ("n" bigint NOT NULL CHECK ("n" > 0))"#, &[]).unwrap();
    assert_eq!(err(db.execute(r#"CREATE TABLE IF NOT EXISTS "checked" ("n" bigint NOT NULL CHECK ("n" > 1))"#, &[])), (ErrorKind::BadRow, String::new(), "constraint mismatch".into()));
    assert_eq!(db.execute(r#"CREATE TABLE IF NOT EXISTS "checked" ("n" bigint NOT NULL CHECK ("n" > 0))"#, &[]).unwrap(), 0);
    assert_eq!(db.query(r#"SELECT count(*) AS n FROM pg_class WHERE relpersistence = 't'"#, &[]).unwrap(), vec![r#"{"n":0}"#], "no temporary table is left");
}

/// Services starting together each make their tables: every createTable succeeds, as on SQLite.
#[test]
fn concurrent_create_table_succeeds_everywhere() {
    let Some(admin) = server("concurrent_create_table_succeeds_everywhere") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(8);
    let made: Vec<Result<usize, DataError>> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8).map(|_| scope.spawn(|| database.connect().and_then(|db| db.execute(ITEMS, &[])))).collect();
        handles.into_iter().map(|h| h.join().unwrap()).collect()
    });
    assert!(made.iter().all(Result::is_ok), "{made:?}");
}

/// The same promise however the creators interleave (D-3171): rounds of eight connections making one table, their
/// starts spread over a few milliseconds so that some arrive while another's creation commits. PostgreSQL reports
/// that race as the relation that exists (42P07), a catalogue key taken (23505) or the table's type that exists
/// (42710); every createTable still succeeds. A failure names its round and connection.
#[test]
fn concurrent_create_table_succeeds_however_the_creators_interleave() {
    let Some(admin) = server("concurrent_create_table_succeeds_however_the_creators_interleave") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(8);
    const ROUNDS: usize = 120;
    let start = std::sync::Barrier::new(8);
    let failures: Vec<String> = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..8u64).map(|i| {
            let (database, start) = (&database, &start);
            scope.spawn(move || {
                let mut failed = Vec::new();
                let db = database.connect().map_err(|e| failed.push(format!("connection {i}: {e:?}"))).ok();
                for round in 0..ROUNDS {
                    start.wait();
                    // microseconds from one connection's start to the next one's
                    std::thread::sleep(Duration::from_micros([200, 400, 600, 800][round % 4] * i));
                    let sql = ITEMS.replace(r#""items""#, &format!(r#""items_{round}""#));
                    if let Some(Err(e)) = db.as_ref().map(|db| db.execute(&sql, &[])) {
                        failed.push(format!("round {round}, connection {i}: {e:?}"));
                    }
                }
                failed
            })
        }).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    assert!(failures.is_empty(), "{} of {} createTable calls failed: {failures:?}", failures.len(), ROUNDS * 8);
}

/// A result larger than one read: rows arrive whole however the stream is cut.
#[test]
fn a_large_result_reads_whole() {
    let Some(admin) = server("a_large_result_reads_whole") else { return };
    let fresh = Fresh::new(&admin);
    let db = fresh.open(1).connect().unwrap();
    let rows = db.query(r#"/*fortis.data {"params":[],"columns":["Int","String"]}*/ SELECT n AS n, repeat('x', 1000) AS s FROM generate_series(1, 5000) AS n"#, &[]).unwrap();
    assert_eq!(rows.len(), 5000);
    assert_eq!(rows[4999], format!(r#"{{"n":5000,"s":"{}"}}"#, "x".repeat(1000)));
}

/// The Database and its connections cross threads as the backends move them (Database is Shareable).
#[test]
fn the_data_handles_are_send_and_the_database_sync() {
    fn send<T: Send>() {}
    fn sync<T: Sync>() {}
    send::<Database>();
    sync::<Database>();
    send::<fortis_runtime::data::Db>();
    send::<fortis_runtime::data::Tx>();
}

fn folder(files: &[(&str, &str)]) -> (fortis_runtime::test_capabilities::Folder, std::path::PathBuf) {
    let root = fortis_runtime::test_capabilities::Folder::new().unwrap();
    let dir = root.path().canonicalize().unwrap().join("migrations");
    std::fs::create_dir(&dir).unwrap();
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    (root, dir)
}

#[test]
fn migrations_apply_once_with_engine_twins_and_refuse_transaction_control() {
    let Some(admin) = server("migrations_apply_once_with_engine_twins_and_refuse_transaction_control") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(4);
    let (_root, dir) = folder(&[
        ("0001_items.sql", "CREATE TABLE items (id bigint PRIMARY KEY, name text NOT NULL);\nCREATE INDEX items_by_name ON items (name);"),
        ("0002_verified.postgres.sql", "ALTER TABLE items ADD COLUMN verified boolean NOT NULL DEFAULT FALSE;"),
        ("0002_verified.sqlite.sql", "ALTER TABLE items ADD COLUMN verified INTEGER NOT NULL DEFAULT 0 CHECK (verified IN (0, 1));"),
    ]);
    assert_eq!(database.migrate(&dir).unwrap(), 2);
    assert_eq!(database.migrate(&dir).unwrap(), 0);
    let db = database.connect().unwrap();
    assert_eq!(db.query("SELECT number, name FROM fortis_migrations ORDER BY number", &[]).unwrap(),
               vec![r#"{"number":1,"name":"0001_items.sql"}"#, r#"{"number":2,"name":"0002_verified.sql"}"#]);
    assert_eq!(db.query("SELECT format_type(atttypid, atttypmod) AS t FROM pg_attribute WHERE attrelid = 'items'::regclass AND attname = 'verified'", &[]).unwrap(), vec![r#"{"t":"boolean"}"#]);
    // a changed file is a mismatch before anything runs
    std::fs::write(dir.join("0001_items.sql"), "CREATE TABLE items (id bigint PRIMARY KEY);").unwrap();
    assert_eq!(database.migrate(&dir).unwrap_err().kind, ErrorKind::MigrationMismatch);
    std::fs::write(dir.join("0001_items.sql"), "CREATE TABLE items (id bigint PRIMARY KEY, name text NOT NULL);\nCREATE INDEX items_by_name ON items (name);").unwrap();
    // a file that controls the transaction is refused before anything of it runs
    std::fs::write(dir.join("0003_more.sql"), "CREATE TABLE more (x int);\nCOMMIT;\n").unwrap();
    assert_eq!(err(database.migrate(&dir)), (ErrorKind::Unavailable, String::new(), "migration 0003: COMMIT is not allowed".into()));
    assert!(db.query("SELECT to_regclass('more')::text AS t", &[]).unwrap() == vec![r#"{"t":null}"#]);
    // a failing statement rolls its file back alone
    std::fs::write(dir.join("0003_more.sql"), "CREATE TABLE more (x int);\nINSERT INTO more VALUES ('x');\n").unwrap();
    assert_eq!(database.migrate(&dir).unwrap_err().kind, ErrorKind::Unavailable);
    assert!(db.query("SELECT to_regclass('more')::text AS t", &[]).unwrap() == vec![r#"{"t":null}"#]);
    std::fs::write(dir.join("0003_more.sql"), "CREATE TABLE more (x int);\nINSERT INTO more VALUES (1);\n").unwrap();
    assert_eq!(database.migrate(&dir).unwrap(), 1);
    // a plain file beside its engine twin is a mismatch on every engine
    std::fs::write(dir.join("0004_x.sql"), "SELECT 1;").unwrap();
    std::fs::write(dir.join("0004_x.postgres.sql"), "SELECT 1;").unwrap();
    assert_eq!(database.migrate(&dir).unwrap_err().kind, ErrorKind::MigrationMismatch);
}

/// Concurrent migrators take the advisory lock: each file applies once.
#[test]
fn concurrent_migrators_apply_each_file_once() {
    let Some(admin) = server("concurrent_migrators_apply_each_file_once") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(8);
    let files: Vec<(String, String)> = (1..=5).map(|i| (format!("{i:04}_t{i}.sql"), format!("CREATE TABLE t{i} (x int); SELECT pg_sleep(0.05);"))).collect();
    let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    let (_root, dir) = folder(&refs);
    let total: usize = std::thread::scope(|scope| {
        let handles: Vec<_> = (0..4).map(|_| scope.spawn(|| database.migrate(&dir))).collect();
        handles.into_iter().map(|h| h.join().unwrap().unwrap_or_else(|e| panic!("{e}"))).sum()
    });
    assert_eq!(total, 5);
    let db = database.connect().unwrap();
    assert_eq!(db.query("SELECT count(*) AS n FROM fortis_migrations", &[]).unwrap(), vec![r#"{"n":5}"#]);
}

#[test]
fn sessions_are_stored_on_postgres() {
    let Some(admin) = server("sessions_are_stored_on_postgres") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(2);
    database.connect().unwrap().create_sessions().unwrap();
    database.connect().unwrap().create_sessions().unwrap();
    database.session_start(None, "id1", "{\"who\":1}", "c1", 100, 10).unwrap();
    assert_eq!(database.session_load("id1", 50).unwrap(), Some(("{\"who\":1}".into(), "c1".into())));
    database.session_start(Some("id1"), "id2", "{\"who\":1}", "c2", 200, 60).unwrap();
    assert_eq!(database.session_load("id1", 60).unwrap(), None);
    assert_eq!(database.session_load("id2", 250).unwrap(), None, "expired");
    database.session_start(None, "id3", "{}", "c3", 400, 300).unwrap();
    database.session_end("id3").unwrap();
    assert_eq!(database.session_load("id3", 300).unwrap(), None);
}

/// At the request's deadline the client cancels the statement; the connection stays usable when the server answers
/// the cancel (Platform 4.1, X-1041).
#[test]
fn the_request_deadline_cancels_the_statement() {
    let Some(admin) = server("the_request_deadline_cancels_the_statement") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(2);
    let db = database.connect().unwrap();
    let begun = Instant::now();
    {
        let _deadline = fortis_runtime::request_limits::activate(Some(Instant::now() + Duration::from_millis(300)));
        assert_eq!(err(db.query("SELECT pg_sleep(20) AS slept", &[])), (ErrorKind::Busy, String::new(), "request deadline passed".into()));
    }
    assert!(begun.elapsed() < Duration::from_secs(5), "cancelled, not waited out: {:?}", begun.elapsed());
    assert_eq!(db.query("SELECT 1 AS n", &[]).unwrap(), vec![r#"{"n":1}"#]);
    {
        let _deadline = fortis_runtime::request_limits::activate(Some(Instant::now() - Duration::from_millis(1)));
        assert_eq!(err(database.connect()).2, "request deadline passed");
        assert_eq!(err(db.query("SELECT 1 AS n", &[])).2, "request deadline passed");
    }
    let mut tx = db.begin().unwrap();
    tx.query("SELECT 1 AS n", &[]).unwrap();
    {
        let _deadline = fortis_runtime::request_limits::activate(Some(Instant::now() + Duration::from_millis(200)));
        assert_eq!(err(tx.query("SELECT pg_sleep(20) AS slept", &[])).0, ErrorKind::Busy);
        tx.rollback().unwrap();
    }
    assert_eq!(db.query("SELECT 3 AS n", &[]).unwrap(), vec![r#"{"n":3}"#]);
}

/// `poolSize` bounds the connections open at once; one more waits five seconds, then fails `Busy`.
#[test]
fn pool_size_bounds_the_connections_at_once() {
    let Some(admin) = server("pool_size_bounds_the_connections_at_once") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(2);
    let (a, b) = (database.connect().unwrap(), database.connect().unwrap());
    let begun = Instant::now();
    assert_eq!(err(database.connect()), (ErrorKind::Busy, String::new(), "no free connection".into()));
    assert!(begun.elapsed() >= postgres::POOL_WAIT - Duration::from_millis(50));
    {
        let _deadline = fortis_runtime::request_limits::activate(Some(Instant::now() + Duration::from_millis(100)));
        assert_eq!(err(database.connect()).2, "request deadline passed");
    }
    assert!(!database.reachable(), "no connection is free for the readiness check");
    let waiter = std::thread::scope(|scope| {
        let h = scope.spawn(|| database.connect().map(|db| db.query("SELECT 1 AS n", &[]).unwrap()));
        std::thread::sleep(Duration::from_millis(200));
        drop(a);
        h.join().unwrap()
    });
    assert_eq!(waiter.unwrap(), vec![r#"{"n":1}"#]);
    drop(b);
    assert!(database.reachable());
}

/// A wrong password, or a database that does not exist, fails `Postgres.open` at once with the fixed message.
#[test]
fn a_bad_url_fails_at_open() {
    let Some(admin) = server("a_bad_url_fails_at_open") else { return };
    let t = parse_url(&admin).unwrap();
    let host = if t.host.contains(':') { format!("[{}]", t.host) } else { t.host.clone() };
    let bad_password = format!("postgres://{}:wrong-password@{host}:{}/{}?sslmode=disable", encode(&t.user), t.port, encode(&t.database));
    assert_eq!(err(Database::postgres(&bad_password, 1, None, None, false)), (ErrorKind::Unavailable, String::new(), "database unavailable".into()));
    assert_eq!(err(Database::postgres(&url_for(&admin, "fortis_no_such_database", false), 1, None, None, false)).2, "database unavailable");
}

#[test]
fn operations_are_traced_and_measured_as_postgresql() {
    let Some(admin) = server("operations_are_traced_and_measured_as_postgresql") else { return };
    let fresh = Fresh::new(&admin);
    let db = fresh.open(1).connect().unwrap();
    db.execute(ITEMS, &[]).unwrap();
    db.execute(INSERT, &["\"PRIVATE_VALUE\"".into(), "1".into(), "null".into(), "true".into()]).unwrap();
    let exposition = fortis_runtime::metrics::registry().exposition();
    for (operation, collection) in [("CONNECT", ""), ("CREATE", "items"), ("INSERT", "items")] {
        assert!(exposition.contains(&format!("db_client_operation_duration_seconds_count{{system=\"postgresql\",operation=\"{operation}\",collection=\"{collection}\"}}")), "missing {operation}: {exposition}");
    }
    assert!(!exposition.contains("PRIVATE_VALUE") && !exposition.contains(&fresh.name));
}

/// The pool (design 1.4.6): `Postgres.open`'s connection stays in it, a `Db` gives its connection back when it is
/// idle and healthy, and one whose statement was cancelled, or that a server ended, is closed instead.
#[test]
fn healthy_connections_are_reused_and_others_closed() {
    let Some(admin) = server("healthy_connections_are_reused_and_others_closed") else { return };
    let fresh = Fresh::new(&admin);
    let database = fresh.open(3);
    let pid = || database.connect().unwrap().query("SELECT pg_backend_pid() AS pid", &[]).unwrap();
    let first = pid();
    assert_eq!(pid(), first, "the open's connection, given back and taken again");
    let backends = || fresh.admin.connect().unwrap().query(&format!("SELECT count(*) AS n FROM pg_stat_activity WHERE datname = '{}'", fresh.name), &[]).unwrap();
    assert_eq!(backends(), vec![r#"{"n":1}"#]);
    {
        let db = database.connect().unwrap();
        let _deadline = fortis_runtime::request_limits::activate(Some(Instant::now() + Duration::from_millis(200)));
        assert_eq!(err(db.query("SELECT pg_sleep(20) AS slept", &[])).2, "request deadline passed");
    }
    assert_ne!(pid(), first, "a cancelled connection is closed, not given back");
    let second = pid();
    let killer = fresh.admin.connect().unwrap();
    let victim: Vec<String> = second.iter().map(|r| r.trim_start_matches("{\"pid\":").trim_end_matches('}').to_string()).collect();
    killer.query(&format!("SELECT pg_terminate_backend({}) AS done", victim[0]), &[]).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let db = database.connect().unwrap();
    // a connection the server ended is found out at its next statement, which fails; the one after is a new one
    let _ = db.query("SELECT 1 AS n", &[]);
    drop(db);
    assert_eq!(database.connect().unwrap().query("SELECT 1 AS n", &[]).unwrap(), vec![r#"{"n":1}"#]);
    let (a, b, c) = (database.connect().unwrap(), database.connect().unwrap(), database.connect().unwrap());
    drop((a, b, c));
    assert_eq!(backends(), vec![r#"{"n":3}"#], "three kept idle, the pool's size");
    drop(database);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(backends(), vec![r#"{"n":0}"#], "destroying the Database closes its idle connections");
}

// ---- TLS, when the server serves the repository's test certificate ---------------------------------------------------

#[test]
fn tls_verifies_the_server_against_the_given_authorities() {
    let Some(admin) = server("tls_verifies_the_server_against_the_given_authorities") else { return };
    if std::env::var("FORTIS_POSTGRES_TLS").as_deref() != Ok("1") {
        eprintln!("SKIPPED tls_verifies_the_server_against_the_given_authorities: set FORTIS_POSTGRES_TLS=1 for a server with the test certificate");
        return;
    }
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/tls");
    let authority = std::fs::read_to_string(fixtures.join("authority.pem")).unwrap();
    let untrusted = std::fs::read_to_string(fixtures.join("untrusted.pem")).unwrap();
    let t = parse_url(&admin).unwrap();
    let url = url_for(&admin, &t.database, true);
    let database = Database::postgres(&url, 1, Some(&authority), None, false).unwrap();
    assert_eq!(database.connect().unwrap().query("SELECT ssl::text AS ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()", &[]).unwrap(), vec![r#"{"ssl":"true"}"#]);
    assert_eq!(err(Database::postgres(&url, 1, Some(&untrusted), None, false)).2, "the server's certificate is not trusted");
    let by_name = url.replacen(&format!("@{}:", t.host), "@localhost:", 1);
    assert!(Database::postgres(&by_name, 1, Some(&authority), None, false).is_ok(), "the certificate names localhost too");
}

// ---- the wire transcripts, against the scripted server -----------------------------------------------------------

/// The scripted server (tests/python/data_runtime/postgres_server.py), which stops when its standard input closes.
struct Scripted {
    child: std::process::Child,
    stdin: Option<std::process::ChildStdin>,
    ports: Json,
}

impl Scripted {
    fn start() -> Scripted {
        use std::io::BufRead;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().unwrap();
        let mut child = std::process::Command::new(fortis_testkit::process::python())
            .arg("-I")
            .arg(root.join("tests/python/data_runtime/postgres_server.py"))
            .current_dir(&root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("start the scripted server");
        let stdin = child.stdin.take();
        let mut line = String::new();
        std::io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        Scripted { child, stdin, ports: Json::parse(line.trim()).expect("the scripted server's ports") }
    }

    fn port(&self, name: &str) -> i64 {
        self.ports.get(name).and_then(Json::as_i64).unwrap()
    }

    /// The record of the row's last connection.
    fn record(&self, name: &str) -> Json {
        use std::io::{BufRead, Write};
        let mut s = std::net::TcpStream::connect(("127.0.0.1", self.port("control") as u16)).unwrap();
        s.write_all(format!("{name}\n").as_bytes()).unwrap();
        let mut line = String::new();
        std::io::BufReader::new(s).read_line(&mut line).unwrap();
        Json::parse(line.trim()).unwrap()
    }
}

impl Drop for Scripted {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.wait();
    }
}

fn outcome<T>(r: Result<T, DataError>, ok: impl FnOnce(T) -> Json) -> Json {
    match r {
        Ok(v) => ok(v),
        Err(e) => Json::Obj([("failure".to_string(), Json::Arr(vec![Json::str(kind_name(e.kind)), Json::str(e.detail)]))].into_iter().collect()),
    }
}

fn rows_json(rows: Vec<String>) -> Json {
    Json::Arr(rows.into_iter().map(Json::str).collect())
}

/// Every row of tests/cases/data/postgres_wire.json: the outcome, and what the client sent on the row's last
/// connection, line by line, as the scripted server read it (interpreter/postgres.py is held to the same lines).
#[test]
fn wire_transcripts_play_as_the_table_says() {
    let server = Scripted::start();
    let authority = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../tests/fixtures/tls/authority.pem")).unwrap();
    for row in fortis_testkit::read_cases("data/postgres_wire.json") {
        let i = &row.input;
        let tls = i.get("tls").and_then(Json::as_bool).unwrap();
        let port = server.port(s(i.get("listener").unwrap()));
        let password = i.get("password").and_then(Json::as_str).map(|p| format!(":{}", encode(p))).unwrap_or_default();
        let url = format!("postgres://{}{password}@127.0.0.1:{port}/shop?sslmode={}", row.name, if tls { "verify-full" } else { "disable" });
        let certificates = tls.then_some(authority.as_str());
        let operation = s(i.get("operation").unwrap());
        let sql = i.get("sql").and_then(Json::as_str).unwrap_or("");
        let params: Vec<String> = i.get("params").and_then(Json::as_arr).map(|a| a.iter().map(|p| s(p).to_string()).collect()).unwrap_or_default();
        let deadline = i.get("deadline_ms").and_then(Json::as_i64).map(|ms| Duration::from_millis(ms as u64));
        let mut got: std::collections::BTreeMap<String, Json> = std::collections::BTreeMap::new();
        match Database::postgres(&url, 1, certificates, None, false) {
            Err(e) => { got.insert("failure".into(), Json::Arr(vec![Json::str(kind_name(e.kind)), Json::str(e.detail)])); }
            Ok(database) if operation == "open" => { got.insert("ok".into(), Json::Bool(true)); drop(database); }
            Ok(database) => {
                let db = database.connect().unwrap_or_else(|e| panic!("{}: connect: {e}", row.name));
                let first = {
                    let _deadline = deadline.map(|d| fortis_runtime::request_limits::activate(Some(Instant::now() + d)));
                    match operation {
                        "query" | "query_twice" => outcome(db.query(sql, &params), |r| Json::Obj([("rows".to_string(), rows_json(r))].into_iter().collect())),
                        "execute" => outcome(db.execute(sql, &params), |n| Json::Obj([("affected".to_string(), Json::Int(n as i64))].into_iter().collect())),
                        "transaction" => {
                            let mut tx = db.begin().unwrap_or_else(|e| panic!("{}: begin: {e}", row.name));
                            let statement = outcome(tx.execute(sql, &params), |n| Json::Obj([("affected".to_string(), Json::Int(n as i64))].into_iter().collect()));
                            let commit = match tx.commit() { Ok(()) => Json::str("ok"), Err(e) => Json::Arr(vec![Json::str(kind_name(e.kind)), Json::str(e.detail)]) };
                            got.insert("statement".into(), statement);
                            got.insert("commit".into(), commit);
                            Json::Null
                        }
                        other => panic!("{}: operation {other}", row.name),
                    }
                };
                if let Json::Obj(o) = first {
                    if o.contains_key("failure") { got.insert("failure_at".into(), Json::str("statement")); }
                    got.extend(o);
                }
                if operation == "query_twice" {
                    got.insert("then".into(), db.query(sql, &params).map(rows_json).unwrap_or_else(|e| panic!("{}: second query: {e}", row.name)));
                }
                drop(db);
                drop(database);
            }
        }
        let mut expect = match &row.expect { Json::Obj(o) => o.clone(), other => panic!("{other:?}") };
        let sent = expect.remove("sent");
        assert_eq!(Json::Obj(got), Json::Obj(expect), "{}", row.name);
        if let Some(sent) = sent {
            assert_eq!(server.record(&row.name), sent, "{}: what the client sent", row.name);
        }
    }
}
