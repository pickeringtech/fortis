//! The data kit's intrinsics (X-969, X-976), shared by VM and native code, on SQLite and, with the `postgres`
//! feature, PostgreSQL (X-1407). The engine is a run-time property of a `Database`, fixed by the call that made it
//! (`Database::open` or `Database::postgres`); `Db` and `Tx` run each statement on their database's engine, and the
//! `*_for` operations take one statement text per engine and run the one for theirs.
//! Canonical text parameters and rows; the generated model codec retains nominal and refinement checks.
//! Fixed statement metadata is documented in docs/delivery/v0.3.1-R-runtime.md.
#![forbid(unsafe_code)]

use crate::{float, json};
use fortis_diag::Json;
use rusqlite::{
    config::DbConfig,
    limits::Limit,
    params_from_iter,
    types::{Value, ValueRef},
    Connection, OptionalExtension,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
mod migrations;
pub use migrations::{file_name as migration_file_name, select as select_migrations};
pub mod sessions;
/// Sign-ins in progress (`fortis.security.openid`; X-1418).
pub mod openid;
#[cfg(feature = "postgres")]
pub mod postgres;
#[cfg(feature = "postgres")]
pub mod postgres_split;
#[cfg(feature = "postgres")]
mod postgres_data;

/// The tables the kit keeps in an application's database, each read from where it is declared (the ledger in
/// migrations.rs, sessions.rs's and openid.rs's tables), so that every protection names them all: no migration on
/// either engine and no raw block changes one (Platform 5.3; deep review P1-5). interpreter/data.py's `kit_tables`
/// reads the same declarations.
pub fn kit_tables() -> [&'static str; 3] {
    [migrations::TABLE, sessions::TABLE, openid::TABLE].map(|sql| {
        let name = sql.strip_prefix("CREATE TABLE IF NOT EXISTS ").unwrap_or(sql);
        &name[..name.find('(').unwrap_or(name.len())]
    })
}

/// The engine a `Database` runs on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Engine {
    Sqlite,
    Postgres,
}

impl Engine {
    /// OpenTelemetry's `db.system.name` (Platform 6.6).
    pub fn system(self) -> &'static str {
        match self { Engine::Sqlite => "sqlite", Engine::Postgres => "postgresql" }
    }
    /// The text of a statement pair for this engine. An empty PostgreSQL text is a model whose storage name
    /// PostgreSQL would truncate (P-D5); an empty SQLite text beside a PostgreSQL one is a statement for PostgreSQL
    /// alone. Both fail before anything is sent.
    pub fn choose<'a>(self, sqlite: &'a str, postgres: &'a str) -> Result<&'a str> {
        match self {
            Engine::Sqlite if sqlite.is_empty() && !postgres.is_empty() => Err(unavailable("statement for PostgreSQL on a SQLite database")),
            Engine::Sqlite => Ok(sqlite),
            Engine::Postgres if postgres.is_empty() => Err(unavailable("name longer than PostgreSQL's 63 bytes")),
            Engine::Postgres => Ok(postgres),
        }
    }
}

pub const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The generated SQL's operation and collection only. String literals and bound values are never labels.
/// Keep this tokenizer in agreement with interpreter/data.py `trace_labels`.
fn trace_labels(text: &str) -> (String, String) {
    let text = if text.starts_with("/*fortis.data ") { text.split_once("*/").map_or("", |(_, sql)| sql) } else { text };
    let chars: Vec<char> = text.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c) { i += 1; continue; }
        if c == '\'' || c == '"' {
            let start = i;
            let mut end = i + 1;
            let mut closed = false;
            while end < chars.len() {
                if chars[end] == c {
                    if chars.get(end + 1) == Some(&c) { end += 2; continue; }
                    end += 1; closed = true; break;
                }
                end += 1;
            }
            if closed || c == '\'' {
                tokens.push(if c == '\'' { "?".into() } else { chars[start..end].iter().collect::<String>() });
                i = end; continue;
            }
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i; i += 1;
            while chars.get(i).is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_') { i += 1; }
            tokens.push(chars[start..i].iter().collect::<String>());
        } else { tokens.push(c.to_string()); i += 1; }
    }
    let operation = tokens.first().map_or(String::new(), |s| s.to_ascii_uppercase());
    let keyword = match operation.as_str() {
        "SELECT" | "DELETE" => "FROM", "INSERT" => "INTO", "UPDATE" => "UPDATE", "CREATE" => "TABLE",
        _ => return ("OTHER".into(), String::new()),
    };
    let Some(mut at) = tokens.iter().position(|s| s.eq_ignore_ascii_case(keyword)).map(|i| i + 1) else { return (operation, String::new()); };
    if tokens.get(at..at + 3).is_some_and(|slice| slice.iter().zip(["IF", "NOT", "EXISTS"]).all(|(s, word)| s.eq_ignore_ascii_case(word))) { at += 3; }
    let mut table = tokens.get(at).cloned().unwrap_or_default();
    if table.starts_with('"') { table = table.get(1..table.len().saturating_sub(1)).unwrap_or("").replace("\"\"", "\""); }
    if !table.as_bytes().first().is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') || !table.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') { table.clear(); }
    (operation, table)
}

/// RAII records refused operations and unwinding too, without changing the data operation's result.
struct Operation {
    engine: Engine,
    operation: String,
    collection: String,
    begun: Instant,
    span: Option<crate::tracing::Span>,
}
impl Operation {
    fn new(engine: Engine, operation: &str, collection: &str) -> Self {
        use crate::tracing::{self, Attribute};
        let begun = Instant::now();
        let mut attrs = vec![
            ("db.system.name".into(), Attribute::String(engine.system().into())),
            ("db.operation.name".into(), Attribute::String(operation.into())),
        ];
        if !collection.is_empty() { attrs.push(("db.collection.name".into(), Attribute::String(collection.into()))); }
        let name = if collection.is_empty() { operation.to_string() } else { format!("{operation} {collection}") };
        let span = tracing::start(&name, 3, attrs, None);
        Self { engine, operation: operation.into(), collection: collection.into(), begun, span }
    }
    fn sql(engine: Engine, sql: &str) -> Self {
        let (operation, collection) = trace_labels(sql);
        Self::new(engine, &operation, &collection)
    }
}
impl Drop for Operation {
    fn drop(&mut self) {
        crate::metrics::registry().record_db_system(self.engine.system(), &self.operation, &self.collection, self.begun.elapsed().as_nanos().min(i128::MAX as u128) as i128);
        if let Some(span) = self.span.take() { span.finish(); }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    Busy,
    Conflict,
    BadRow,
    Unavailable,
    MigrationMismatch,
    /// `network.not_allowed`: the database's host is outside the `Network`'s `allowHosts` list; `detail` is the host
    NotAllowed,
    /// `network.unreachable`: a test's `Network` reaches loopback alone; `detail` is the host
    Unreachable,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DataError {
    pub kind: ErrorKind,
    pub detail: String,
    pub column: String,
}
impl std::fmt::Display for DataError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.kind, self.detail)
    }
}
impl std::error::Error for DataError {}
type Result<T> = std::result::Result<T, DataError>;
fn bad(column: &str, detail: impl Into<String>) -> DataError {
    DataError {
        kind: ErrorKind::BadRow,
        detail: detail.into(),
        column: column.into(),
    }
}
fn unavailable(detail: impl Into<String>) -> DataError {
    DataError {
        kind: ErrorKind::Unavailable,
        detail: detail.into(),
        column: String::new(),
    }
}
fn busy(detail: &str) -> DataError {
    DataError {
        kind: ErrorKind::Busy,
        column: String::new(),
        detail: detail.into(),
    }
}
impl From<rusqlite::Error> for DataError {
    fn from(e: rusqlite::Error) -> Self {
        if crate::request_limits::remaining().is_some_and(|d| d.is_zero()) { return busy("request deadline passed") }
        let kind = match &e {
            rusqlite::Error::SqliteFailure(code, _) => match code.extended_code {
                1555 | 2067 | 787 | 2579 => ErrorKind::Conflict, // PRIMARYKEY, UNIQUE, FOREIGNKEY
                n if n & 255 == 5 || n & 255 == 6 => ErrorKind::Busy,
                275 | 1299 | 3091 | 20 => ErrorKind::BadRow, // CHECK, NOT NULL, STRICT datatype, mismatch
                _ => ErrorKind::Unavailable,
            },
            _ => ErrorKind::Unavailable,
        };
        Self {
            kind,
            column: String::new(),
            // Never expose rusqlite's display text (it can include the opened path).
            detail: match &e {
                rusqlite::Error::SqliteFailure(code, _) => engine_message(code.extended_code),
                _ => "database unavailable",
            }
            .into(),
        }
    }
}
fn engine_message(code: i32) -> &'static str {
    match code {
        1555 => "PRIMARY KEY constraint failed",
        2067 => "UNIQUE constraint failed",
        787 => "FOREIGN KEY constraint failed",
        2579 => "rowid constraint failed",
        275 => "CHECK constraint failed",
        1299 => "NOT NULL constraint failed",
        3091 => "datatype constraint failed",
        _ => match code & 255 {
            1 => "SQL logic error",
            2 => "internal logic error",
            3 => "access permission denied",
            4 => "query aborted",
            5 => "database is locked",
            6 => "database table is locked",
            7 => "out of memory",
            8 => "attempt to write a readonly database",
            9 => "interrupted",
            10 => "disk I/O error",
            11 => "database disk image is malformed",
            12 => "unknown operation",
            13 => "database or disk is full",
            14 => "unable to open database file",
            15 => "locking protocol",
            16 => "database is empty",
            17 => "database schema has changed",
            18 => "string or blob too big",
            19 => "constraint failed",
            20 => "datatype mismatch",
            21 => "bad parameter or other API misuse",
            22 => "large file support is disabled",
            23 => "authorization denied",
            24 => "auxiliary database format error",
            25 => "column index out of range",
            26 => "file is not a database",
            27 => "notification message",
            28 => "warning message",
            _ => "database unavailable",
        },
    }
}
fn request_deadline(conn: &Connection) -> Result<()> {
    let left = crate::request_limits::remaining();
    if left.is_some_and(|d| d.is_zero()) { return Err(busy("request deadline passed")) }
    conn.busy_timeout(left.map_or(BUSY_TIMEOUT, |d| Duration::from_millis(d.as_millis() as u64 + u64::from(d.subsec_nanos() % 1_000_000 != 0)).min(BUSY_TIMEOUT)))?;
    Ok(())
}
fn cleanup_deadline(state: &State) -> crate::request_limits::Guard {
    if let Link::Sqlite(conn) = &state.conn { let _ = conn.busy_timeout(BUSY_TIMEOUT); }
    crate::request_limits::activate(None)
}

fn harden(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "trusted_schema", false)?;
    conn.pragma_update(None, "cell_size_check", true)?;
    conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, 1_000_000_000)?;
    conn.set_limit(Limit::SQLITE_LIMIT_TRIGGER_DEPTH, 1000)?;
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
    Ok(())
}
fn quote(s: &str) -> String {
    Json::str(s).to_line()
}

/// Whether the file SQLite just opened by its path is the held one: the path reaches the held file through no link,
/// SQLite's file is the one the path names (`SQLITE_FCNTL_HAS_MOVED` compares inodes, on POSIX hosts), and the path
/// still reaches the held file through no link. A link left in the path after SQLite's open is refused; a link that
/// was in place for that open alone must be taken out before the first check, put back for SQLite's and taken out
/// again before the last, within microseconds, to pass (D-2107).
fn opened_held(conn: &Connection, held: &crate::test_capabilities::Held, path: &Path) -> bool {
    if !held.still_at(path) { return false }
    #[cfg(unix)]
    {
        let mut moved: std::ffi::c_int = 1;
        if conn.file_control(None::<&str>, rusqlite::FileControl::HasMoved(&mut moved)).is_err() || moved != 0 { return false }
        if !held.still_at(path) { return false }
    }
    #[cfg(not(unix))]
    let _ = conn;
    true
}

#[derive(Debug)]
enum DatabaseInner {
    Sqlite { path: PathBuf },
    #[cfg(feature = "postgres")]
    Postgres(Arc<postgres::Pool>),
}
/// Shareable database authority. Each connection is created on the calling activation's thread.
#[derive(Clone, Debug)]
pub struct Database(Arc<DatabaseInner>);
impl PartialEq for Database {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}
impl Eq for Database {}
fn deadline_passed() -> bool {
    crate::request_limits::remaining().is_some_and(|d| d.is_zero())
}
impl Database {
    /// `path` has already been authorised by the backend's FileSystem adapter.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if path.as_os_str().is_empty() || path == Path::new(":memory:") {
            return Err(unavailable("expected a file path for a WAL database"));
        }
        let path = std::path::absolute(path).map_err(|_| unavailable("database unavailable"))?;
        let db = Self(Arc::new(DatabaseInner::Sqlite { path }));
        db.connect_file(true)?;
        Ok(db)
    }
    /// `Postgres.open(network, url:, poolSize:, certificates:)` (X-1407): `url` is the secret URL, `hosts` the list
    /// the `Network` was narrowed to and `loopback` whether it is a test's. The host is checked before anything is
    /// looked up; then one connection proves the server and the credentials (P-D2).
    #[cfg(feature = "postgres")]
    pub fn postgres(url: &str, pool_size: usize, certificates: Option<&str>, hosts: Option<&crate::egress::Hosts>, loopback: bool) -> Result<Self> {
        let _operation = Operation::new(Engine::Postgres, "CONNECT", "");
        if deadline_passed() { return Err(busy("request deadline passed")) }
        let config = postgres::Config::new(url, pool_size, certificates, hosts, loopback)?;
        Ok(Self(Arc::new(DatabaseInner::Postgres(postgres::Pool::open(config)?))))
    }
    pub fn engine(&self) -> Engine {
        match &*self.0 {
            DatabaseInner::Sqlite { .. } => Engine::Sqlite,
            #[cfg(feature = "postgres")]
            DatabaseInner::Postgres(_) => Engine::Postgres,
        }
    }
    pub fn connect(&self) -> Result<Db> {
        match &*self.0 {
            DatabaseInner::Sqlite { .. } => self.connect_file(false),
            #[cfg(feature = "postgres")]
            DatabaseInner::Postgres(pool) => {
                let _operation = Operation::new(Engine::Postgres, "CONNECT", "");
                if deadline_passed() { return Err(busy("request deadline passed")) }
                let session = postgres::Session::new(pool.clone())?;
                Ok(Db(Arc::new(Mutex::new(State { conn: Link::Postgres(session), live: false, broken: false, aborted: false })), Engine::Postgres))
            }
        }
    }
    fn connect_file(&self, create: bool) -> Result<Db> {
        let _operation = Operation::new(Engine::Sqlite, "CONNECT", "");
        let DatabaseInner::Sqlite { path } = &*self.0 else { return Err(unavailable("database unavailable")) };
        if deadline_passed() { return Err(busy("request deadline passed")) }
        // No lock: a connection holds the file it opens and sets its own connection's settings, so the request pool's
        // threads open theirs at once (D-1857); `journal_mode=WAL` on a database the first open put in WAL mode changes
        // nothing.
        // The file is reached through no link and held, a regular file only, as FileSystem's opens reach one; only
        // `Sqlite.open` (`create`) makes it, there, exclusively. SQLite, which opens by path, therefore never makes
        // the database file, so a link swapped into the path during its open cannot make one outside the root (D-2106).
        use crate::test_capabilities::{self as confine, Refusal};
        let held = confine::hold(path, create).map_err(|r| match r {
            Refusal::Unsupported => unavailable(confine::UNSUPPORTED),
            _ => unavailable("unable to open database file"),
        })?;
        #[cfg(test)]
        tests::between_hold_and_open();
        // No URI or extension loading: only an authorised filesystem path, never created here.
        let mut conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        // What SQLite opened is the held file, before anything is read or written (D-2106, D-2107).
        if !opened_held(&conn, &held, path) {
            return Err(unavailable("unable to open database file"));
        }
        conn.progress_handler(100, Some(|| crate::request_limits::remaining().is_some_and(|d| d.is_zero())))?;
        request_deadline(&conn)?;
        harden(&conn)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if mode.to_lowercase() != "wal" {
            return Err(unavailable("database does not support WAL mode"));
        }
        Ok(Db(Arc::new(Mutex::new(State {
            conn: Link::Sqlite(conn),
            live: false,
            broken: false,
            aborted: false,
        })), Engine::Sqlite))
    }
    /// A trivial query succeeds. On PostgreSQL every wait of the check ends within five seconds (Platform 2.3).
    pub fn reachable(&self) -> bool {
        let engine = self.engine();
        let _operation = Operation::new(engine, "REACHABLE", "");
        let _within = (engine == Engine::Postgres).then(|| {
            let five = Instant::now() + BUSY_TIMEOUT;
            crate::request_limits::activate(Some(crate::request_limits::deadline().map_or(five, |d| d.min(five))))
        });
        self.connect()
            .and_then(|db| db.query("SELECT 1 AS ready", &[]))
            .is_ok()
    }
}
/// A connection, on its engine.
#[derive(Debug)]
enum Link {
    Sqlite(Connection),
    #[cfg(feature = "postgres")]
    Postgres(postgres::Session),
}
#[derive(Debug)]
struct State {
    conn: Link,
    live: bool,
    broken: bool,
    aborted: bool,
}
/// Db and Tx are non-copyable activation authorities. The mutex also permits VM task transport.
/// Only Database is Shareable in Fortis. A Tx keeps its originating connection alive.
#[derive(Debug)]
pub struct Db(Arc<Mutex<State>>, Engine);
#[derive(Debug)]
pub struct Tx {
    state: Arc<Mutex<State>>,
    engine: Engine,
    done: bool,
    cleanup_errors: Vec<DataError>,
}
impl State {
    fn sqlite(&mut self) -> Result<&mut Connection> {
        match &mut self.conn {
            Link::Sqlite(c) => Ok(c),
            #[cfg(feature = "postgres")]
            Link::Postgres(_) => Err(unavailable("expected a SQLite connection")),
        }
    }
    /// The request's deadline: on SQLite it also bounds the busy timeout.
    fn deadline(&self) -> Result<()> {
        match &self.conn {
            Link::Sqlite(c) => request_deadline(c),
            #[cfg(feature = "postgres")]
            Link::Postgres(_) => if deadline_passed() { Err(busy("request deadline passed")) } else { Ok(()) },
        }
    }
    fn in_transaction(&self) -> bool {
        match &self.conn {
            Link::Sqlite(c) => !c.is_autocommit(),
            #[cfg(feature = "postgres")]
            Link::Postgres(s) => s.in_transaction(),
        }
    }
    /// Whether a rollback has a transaction to end: on PostgreSQL a failed one too.
    fn open_transaction(&self) -> bool {
        match &self.conn {
            Link::Sqlite(c) => !c.is_autocommit(),
            #[cfg(feature = "postgres")]
            Link::Postgres(s) => s.open_transaction(),
        }
    }
    fn check_tx(&mut self) -> Result<()> {
        self.deadline()?;
        if !self.in_transaction() {
            self.aborted = true;
        }
        if self.aborted {
            return Err(unavailable(match self.conn {
                Link::Sqlite(_) => "transaction aborted by SQLite",
                #[cfg(feature = "postgres")]
                Link::Postgres(_) => postgres::ABORTED,
            }));
        }
        self.check(true)
    }
    fn statement_result<T>(&mut self, result: Result<T>) -> Result<T> {
        if result.is_err() && !self.in_transaction() {
            self.aborted = true;
        }
        result
    }

    fn check(&self, tx: bool) -> Result<()> {
        self.deadline()?;
        if self.broken {
            return Err(unavailable("connection unusable after failed rollback"));
        }
        if self.live && !tx {
            return Err(busy("Db has a live Tx"));
        }
        Ok(())
    }
    fn execute(&mut self, sql: &str, params: &[String], tx: bool) -> Result<usize> {
        match &mut self.conn {
            Link::Sqlite(c) => execute(c, sql, params),
            #[cfg(feature = "postgres")]
            Link::Postgres(s) => postgres_data::execute(s, sql, params, tx),
        }
    }
    fn query(&mut self, sql: &str, params: &[String], tx: bool) -> Result<Vec<String>> {
        match &mut self.conn {
            Link::Sqlite(c) => query(c, sql, params),
            #[cfg(feature = "postgres")]
            Link::Postgres(s) => postgres_data::query(s, sql, params, tx),
        }
    }
}
impl Db {
    pub fn engine(&self) -> Engine {
        self.1
    }
    pub fn begin(&self) -> Result<Tx> {
        let _operation = Operation::new(self.1, "BEGIN", "");
        let mut state = self.0.try_lock().map_err(|_| busy("connection in use"))?;
        state.check(false)?;
        match &mut state.conn {
            Link::Sqlite(c) => c.execute_batch("BEGIN IMMEDIATE")?,
            #[cfg(feature = "postgres")]
            Link::Postgres(s) => postgres_data::begin(s)?,
        }
        state.live = true;
        state.aborted = false;
        Ok(Tx {
            state: self.0.clone(),
            engine: self.1,
            done: false,
            cleanup_errors: vec![],
        })
    }
    /// One statement on this connection's engine.
    pub fn execute(&self, sql: &str, params: &[String]) -> Result<usize> {
        let _operation = Operation::sql(self.1, sql);
        let mut state = self.0.try_lock().map_err(|_| busy("connection in use"))?;
        state.check(false)?;
        state.execute(sql, params, false)
    }
    pub fn query(&self, sql: &str, params: &[String]) -> Result<Vec<String>> {
        let _operation = Operation::sql(self.1, sql);
        let mut state = self.0.try_lock().map_err(|_| busy("connection in use"))?;
        state.check(false)?;
        state.query(sql, params, false)
    }
    /// The statement of a pair for this connection's engine (`Engine::choose`).
    pub fn execute_for(&self, sqlite: &str, postgres: &str, params: &[String]) -> Result<usize> {
        self.execute(self.1.choose(sqlite, postgres)?, params)
    }
    pub fn query_for(&self, sqlite: &str, postgres: &str, params: &[String]) -> Result<Vec<String>> {
        self.query(self.1.choose(sqlite, postgres)?, params)
    }
}
impl Tx {
    fn check(&self) -> Result<()> {
        if deadline_passed() { return Err(busy("request deadline passed")) }
        if self.done {
            Err(unavailable("Tx has been consumed"))
        } else {
            Ok(())
        }
    }
    pub fn engine(&self) -> Engine {
        self.engine
    }
    pub fn execute(&self, sql: &str, params: &[String]) -> Result<usize> {
        let _operation = Operation::sql(self.engine, sql);
        self.check()?;
        let mut state = self
            .state
            .try_lock()
            .map_err(|_| busy("connection in use"))?;
        state.check_tx()?;
        let result = state.execute(sql, params, true);
        state.statement_result(result)
    }
    pub fn query(&self, sql: &str, params: &[String]) -> Result<Vec<String>> {
        let _operation = Operation::sql(self.engine, sql);
        self.check()?;
        let mut state = self
            .state
            .try_lock()
            .map_err(|_| busy("connection in use"))?;
        state.check_tx()?;
        let result = state.query(sql, params, true);
        state.statement_result(result)
    }
    pub fn execute_for(&self, sqlite: &str, postgres: &str, params: &[String]) -> Result<usize> {
        self.execute(self.engine.choose(sqlite, postgres)?, params)
    }
    pub fn query_for(&self, sqlite: &str, postgres: &str, params: &[String]) -> Result<Vec<String>> {
        self.query(self.engine.choose(sqlite, postgres)?, params)
    }
    pub fn commit(&mut self) -> Result<()> {
        let _operation = Operation::new(self.engine, "COMMIT", "");
        self.check()?;
        let result = {
            let mut state = self
                .state
                .try_lock()
                .map_err(|_| busy("connection in use"))?;
            state.check_tx().and_then(|()| match &mut state.conn {
                Link::Sqlite(c) => c.execute_batch("COMMIT").map_err(DataError::from),
                #[cfg(feature = "postgres")]
                Link::Postgres(s) => postgres_data::commit(s),
            })
        };
        if let Err(primary) = result {
            self.abandon();
            return Err(primary);
        }
        self.done = true;
        self.state.lock().unwrap_or_else(|e| e.into_inner()).live = false;
        Ok(())
    }
    pub fn rollback(&mut self) -> Result<()> {
        let _operation = Operation::new(self.engine, "ROLLBACK", "");
        if self.done { return Err(unavailable("Tx has been consumed")) }
        let mut state = self
            .state
            .try_lock()
            .map_err(|_| busy("connection in use"))?;
        let _deadline = cleanup_deadline(&state);
        self.done = true;
        state.live = false;
        if !state.open_transaction() {
            state.aborted = true;
        }
        let needed = match &state.conn {
            Link::Sqlite(_) => !state.aborted,
            #[cfg(feature = "postgres")]
            Link::Postgres(_) => state.open_transaction(),
        };
        if needed {
            let rolled = match &mut state.conn {
                Link::Sqlite(c) => c.execute_batch("ROLLBACK").map_err(DataError::from),
                #[cfg(feature = "postgres")]
                Link::Postgres(s) => postgres_data::rollback(s),
            };
            if let Err(e) = rolled {
                state.broken = true;
                return Err(e);
            }
        }
        Ok(())
    }
    pub fn take_cleanup_errors(&mut self) -> Vec<DataError> {
        std::mem::take(&mut self.cleanup_errors)
    }
    /// Cleanup never replaces an in-flight failure. The adapter drains errors to its structured reporter.
    pub fn abandon(&mut self) {
        if !self.done {
            if let Err(e) = self.rollback() {
                self.cleanup_errors.push(e);
            }
        }
    }
}
impl Drop for Tx {
    fn drop(&mut self) {
        self.abandon();
    }
}

/// A statement and its header. A block's header adds `dialect`, `fields` (each result label's field), `hints` (a raw
/// block's field hints), `scalar` (rows of one column) and `raw` (LR 16.3; X-1406); a model's has params and columns,
/// and no dialect: it runs on either engine.
struct Statement<'a> {
    sql: &'a str,
    params: Vec<String>,
    columns: Vec<String>,
    dialect: Option<String>,
    fields: Option<std::collections::BTreeMap<String, String>>,
    hints: Option<std::collections::BTreeMap<String, String>>,
    scalar: bool,
    raw: bool,
}
fn hint_ok(t: &str) -> bool {
    matches!(t.trim_end_matches('?'), "Int" | "Float" | "Bool" | "String") && !t.ends_with("??")
}
fn text_map(v: Json) -> Result<std::collections::BTreeMap<String, String>> {
    let Json::Obj(m) = v else {
        return Err(unavailable("invalid data metadata"));
    };
    m.into_iter()
        .map(|(k, v)| v.as_str().map(|s| (k, s.to_string())).ok_or_else(|| unavailable("invalid data metadata")))
        .collect()
}
fn statement(text: &str) -> Result<Statement<'_>> {
    let mut out = Statement {
        sql: text,
        params: vec![],
        columns: vec![],
        dialect: None,
        fields: None,
        hints: None,
        scalar: false,
        raw: false,
    };
    if text.starts_with("/*fortis.data ") {
        let end = text
            .find("*/")
            .ok_or_else(|| unavailable("unterminated data metadata"))?;
        let meta =
            Json::parse_unique(&text[14..end]).map_err(|_| unavailable("invalid data metadata"))?;
        let Json::Obj(obj) = meta else {
            return Err(unavailable("invalid data metadata"));
        };
        for (k, v) in obj {
            match k.as_str() {
                "dialect" => {
                    out.dialect = Some(v.as_str().ok_or_else(|| unavailable("invalid data metadata"))?.to_string());
                    continue;
                }
                "scalar" | "raw" => {
                    let flag = v.as_bool().ok_or_else(|| unavailable("invalid data metadata"))?;
                    if k == "scalar" { out.scalar = flag } else { out.raw = flag }
                    continue;
                }
                "fields" => {
                    out.fields = Some(text_map(v)?);
                    continue;
                }
                "hints" => {
                    let hints = text_map(v)?;
                    if hints.values().any(|h| !hint_ok(h)) {
                        return Err(unavailable("invalid data type hint"));
                    }
                    out.hints = Some(hints);
                    continue;
                }
                _ => {}
            }
            let dest = match k.as_str() {
                "params" => &mut out.params,
                "columns" => &mut out.columns,
                _ => return Err(unavailable("invalid data metadata")),
            };
            let Json::Arr(types) = v else {
                return Err(unavailable("invalid data type hint"));
            };
            for t in types {
                let Some(t) = t.as_str() else {
                    return Err(unavailable("invalid data type hint"));
                };
                if !matches!(t.trim_end_matches('?'), "Int" | "Float" | "Bool" | "String")
                    || t.ends_with("??")
                {
                    return Err(unavailable("invalid data type hint"));
                }
                dest.push(t.into());
            }
        }
        out.sql = text[end + 2..].trim();
    }
    let first = out
        .sql
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    if matches!(
        first.as_str(),
        "BEGIN" | "COMMIT" | "END" | "ROLLBACK" | "SAVEPOINT" | "RELEASE" | "ATTACH" | "DETACH"
    ) {
        return Err(unavailable(
            "transaction control is an intrinsic, not a statement",
        ));
    }
    Ok(out)
}
fn bind(text: &str, hint: &str, name: &str) -> Result<Value> {
    let err = || {
        bad(
            name,
            format!(
                "invalid {} value",
                if hint.is_empty() { "scalar" } else { hint }
            ),
        )
    };
    let text = text.trim();
    if text == "null" {
        return if hint.is_empty() || hint.ends_with('?') {
            Ok(Value::Null)
        } else {
            Err(err())
        };
    }
    let kind = hint.trim_end_matches('?');
    let value = if let Some(s) = json::string_value(text) {
        if kind == "Float" {
            match s.as_str() {
                "NaN" => return Err(bad(name, "NaN is not a SQLite value")),
                "Infinity" => Value::Real(f64::INFINITY),
                "-Infinity" => Value::Real(f64::NEG_INFINITY),
                _ => return Err(err()),
            }
        } else {
            Value::Text(s)
        }
    } else if text == "true" || text == "false" {
        if !kind.is_empty() && kind != "Bool" {
            return Err(err());
        }
        Value::Integer(i64::from(text == "true"))
    } else {
        if kind == "Bool" || kind == "String" {
            return Err(err());
        }
        // Enforce JSON's number grammar before Rust's broader numeric parsers (no NaN, inf, +1 or 01).
        let b = text.as_bytes();
        let mut i = usize::from(b.first() == Some(&b'-'));
        if b.get(i) == Some(&b'0') {
            i += 1;
        } else {
            let start = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == start {
                return Err(err());
            }
        }
        let mut real = false;
        if b.get(i) == Some(&b'.') {
            real = true;
            i += 1;
            let start = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == start {
                return Err(err());
            }
        }
        if matches!(b.get(i), Some(b'e' | b'E')) {
            real = true;
            i += 1;
            if matches!(b.get(i), Some(b'+' | b'-')) {
                i += 1;
            }
            let start = i;
            while b.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
            if i == start {
                return Err(err());
            }
        }
        if i != b.len() {
            return Err(err());
        }
        if real || kind == "Float" {
            if kind == "Int" {
                return Err(err());
            }
            Value::Real(text.parse::<f64>().map_err(|_| err())?)
        } else {
            Value::Integer(
                text.parse::<i64>()
                    .map_err(|_| bad(name, "integer outside SQLite Int64 range"))?,
            )
        }
    };
    match (&value, kind) {
        (_, "")
        | (Value::Text(_), "String")
        | (Value::Real(_), "Float")
        | (Value::Integer(_), "Int" | "Bool") => Ok(value),
        _ => Err(err()),
    }
}
fn values(params: &[String], hints: &[String]) -> Result<Vec<Value>> {
    if !hints.is_empty() && params.len() != hints.len() {
        return Err(unavailable("parameter type hint count differs"));
    }
    params
        .iter()
        .enumerate()
        .map(|(i, p)| {
            bind(
                p,
                hints.get(i).map_or("", String::as_str),
                "", // The positional statement contract carries no parameter column name.
            )
        })
        .collect()
}
fn cell(value: ValueRef<'_>, hint: &str, name: &str) -> Result<String> {
    let err = || bad(name, format!("invalid SQLite storage value for {hint}"));
    let kind = hint.trim_end_matches('?');
    if matches!(value, ValueRef::Null) {
        return if hint.is_empty() || hint.ends_with('?') {
            Ok("null".into())
        } else {
            Err(err())
        };
    }
    match (value, kind) {
        (ValueRef::Integer(n), "Bool") if n == 0 || n == 1 => {
            Ok(if n == 0 { "false" } else { "true" }.into())
        }
        (ValueRef::Integer(n), "Int" | "") => Ok(n.to_string()),
        (ValueRef::Integer(n), "Float") => Ok(float_text(n as f64)),
        (ValueRef::Real(n), "Float" | "") if !n.is_nan() => Ok(float_text(n)),
        (ValueRef::Text(s), "String" | "") => Ok(quote(std::str::from_utf8(s).map_err(|_| err())?)),
        _ => Err(err()),
    }
}
fn float_text(n: f64) -> String {
    if n.is_infinite() {
        quote(&float::display(n))
    } else {
        float::display(n)
    }
}
fn is_create(sql: &str) -> bool {
    sql.split_whitespace()
        .take(2)
        .map(str::to_ascii_uppercase)
        .eq(["CREATE", "TABLE"].map(String::from))
}
fn prepare<'c>(conn: &'c Connection, s: &Statement<'_>) -> Result<rusqlite::Statement<'c>> {
    if s.dialect.as_deref().is_some_and(|d| d != "sqlite") {
        return Err(unavailable("statement for PostgreSQL on a SQLite database"));
    }
    Ok(conn.prepare(s.sql)?)
}
/// A raw block's statement runs under the migration authorizer: no transaction control, ATTACH, pragma or change to
/// the kit's tables (LR 16.3).
fn authorised<T>(conn: &mut Connection, text: &str, run: impl FnOnce(&Connection, &Statement<'_>) -> Result<T>) -> Result<T> {
    let s = statement(text)?;
    if !s.raw {
        return run(conn, &s);
    }
    conn.authorizer(Some(migrations::authorizer))?;
    let result = run(conn, &s);
    let cleared = conn.authorizer(None::<fn(rusqlite::hooks::AuthContext<'_>) -> rusqlite::hooks::Authorization>);
    let result = result?;
    cleared?;
    Ok(result)
}
fn execute(conn: &mut Connection, text: &str, params: &[String]) -> Result<usize> {
    authorised(conn, text, |conn, s| execute_statement(conn, s, params))
}
fn query(conn: &mut Connection, text: &str, params: &[String]) -> Result<Vec<String>> {
    authorised(conn, text, |conn, s| query_statement(conn, s, params))
}
fn execute_statement(conn: &Connection, s: &Statement<'_>, params: &[String]) -> Result<usize> {
    let values = values(params, &s.params)?;
    if !s.raw && is_create(s.sql) {
        if !values.is_empty() {
            return Err(unavailable("createTable takes no parameters"));
        }
        return create_table(conn, s.sql);
    }
    let mut stmt = prepare(conn, s)?;
    if stmt.column_count() != 0 {
        return Err(unavailable("execute statement returns rows"));
    }
    Ok(stmt.execute(params_from_iter(values))?)
}
/// One row of a block's statement as canonical JSON: its one value for a scalar row, else an object keyed by the
/// field each label names (`fields`, without regard to ASCII case for a raw block's labels).
fn block_row(row: &rusqlite::Row<'_>, names: &[String], s: &Statement<'_>) -> Result<String> {
    if s.scalar {
        if names.len() != 1 {
            return Err(unavailable("a scalar row has one column"));
        }
        let name = &names[0];
        return cell(row.get_ref(0).map_err(|_| bad(name, "invalid SQLite storage value"))?, s.columns.first().map_or("", String::as_str), name);
    }
    let empty = std::collections::BTreeMap::new();
    let fields = s.fields.as_ref().unwrap_or(&empty);
    let mut parts = vec![];
    let mut seen: Vec<&String> = vec![];
    for (i, name) in names.iter().enumerate() {
        let field = fields
            .get(name)
            .or_else(|| fields.iter().find(|(k, _)| k.to_lowercase() == name.to_lowercase()).map(|(_, v)| v))
            .ok_or_else(|| bad(name, "the column matches no field"))?;
        if seen.contains(&field) {
            return Err(unavailable("duplicate result column"));
        }
        seen.push(field);
        let hint = match &s.hints {
            Some(h) => h.get(field).map_or("", String::as_str),
            None => s.columns.get(i).map_or("", String::as_str),
        };
        parts.push(format!("{}:{}", quote(field), cell(row.get_ref(i).map_err(|_| bad(name, "invalid SQLite storage value"))?, hint, name)?));
    }
    Ok(format!("{{{}}}", parts.join(",")))
}
fn query_statement(conn: &Connection, s: &Statement<'_>, params: &[String]) -> Result<Vec<String>> {
    let values = values(params, &s.params)?;
    let mut stmt = prepare(conn, s)?;
    let block = s.fields.is_some() || s.scalar;
    let names: Vec<String> = stmt.column_names().into_iter().map(String::from).collect();
    if names.is_empty() {
        return Err(unavailable("query statement returns no columns"));
    }
    if !block
        && names
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
            != names.len()
    {
        return Err(unavailable("duplicate result column"));
    }
    if !s.columns.is_empty() && s.columns.len() != names.len() {
        return Err(unavailable("column type hint count differs"));
    }
    let mut rows = stmt.query(params_from_iter(values))?;
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        if block {
            out.push(block_row(row, &names, s)?);
            continue;
        }
        let mut fields = vec![];
        for (i, name) in names.iter().enumerate() {
            fields.push(format!(
                "{}:{}",
                quote(name),
                cell(
                    row.get_ref(i)
                        .map_err(|_| bad(name, "invalid SQLite storage value"))?,
                    s.columns.get(i).map_or("", String::as_str),
                    name
                )?
            ));
        }
        out.push(format!("{{{}}}", fields.join(",")));
    }
    Ok(out)
}

// SQLite schema text tokenisation: strings retain case; identifiers lose quoting and case.
fn definitions(sql: &str) -> Result<Vec<Vec<String>>> {
    let chars: Vec<char> = sql.chars().collect();
    let mut i = 0;
    let mut tokens = vec![];
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if matches!(c, '\'' | '"' | '`' | '[') {
            let close = if c == '[' { ']' } else { c };
            let start = i;
            i += 1;
            let mut value = String::new();
            loop {
                let Some(&n) = chars.get(i) else {
                    return Err(unavailable("invalid schema quote"));
                };
                i += 1;
                if n == close {
                    if close != ']' && chars.get(i) == Some(&close) {
                        value.push(close);
                        i += 1;
                    } else {
                        break;
                    }
                } else {
                    value.push(n);
                }
            }
            tokens.push(if c == '\'' {
                chars[start..i].iter().collect()
            } else {
                value.to_lowercase()
            });
        } else if c.is_ascii_alphanumeric() || c == '_' {
            let start = i;
            i += 1;
            while chars
                .get(i)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
            {
                i += 1;
            }
            tokens.push(chars[start..i].iter().collect::<String>().to_lowercase());
        } else {
            tokens.push(c.to_string());
            i += 1;
        }
    }
    let start = tokens
        .iter()
        .position(|t| t == "(")
        .ok_or_else(|| unavailable("schema has no columns"))?;
    let mut out = vec![];
    let mut part = vec![];
    let mut depth = 0;
    for t in tokens.into_iter().skip(start + 1) {
        if t == ")" && depth == 0 {
            if !part.is_empty() {
                out.push(part);
            }
            return Ok(out);
        }
        if t == "," && depth == 0 {
            out.push(std::mem::take(&mut part));
            continue;
        }
        if t == "(" {
            depth += 1;
        }
        if t == ")" {
            depth -= 1;
        }
        part.push(t);
    }
    Err(unavailable("invalid schema columns"))
}
#[derive(PartialEq)]
struct Column {
    cid: i64,
    name: String,
    typ: String,
    not_null: i64,
    default: Option<String>,
    key: i64,
    hidden: i64,
}
struct Schema {
    columns: Vec<Column>,
    defs: Vec<Vec<String>>,
    strict: bool,
}
fn schema(conn: &Connection, table: &str) -> Result<Schema> {
    let sql: String = conn
        .query_row(
            "SELECT sql FROM sqlite_schema WHERE name=? AND type='table'",
            [table],
            |r| r.get(0),
        )
        .optional()?
        .ok_or_else(|| unavailable(format!("{table}: expected a table")))?;
    let mut stmt = conn.prepare("SELECT * FROM pragma_table_xinfo(?)")?;
    let columns = stmt
        .query_map([table], |r| {
            Ok(Column {
                cid: r.get(0)?,
                name: r.get(1)?,
                typ: r.get(2)?,
                not_null: r.get(3)?,
                default: r.get(4)?,
                key: r.get(5)?,
                hidden: r.get(6)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let strict: bool = conn.query_row(
        "SELECT strict FROM pragma_table_list WHERE name=? AND schema='main'",
        [table],
        |r| r.get(0),
    )?;
    Ok(Schema {
        columns,
        defs: definitions(&sql)?,
        strict,
    })
}
fn create_table(conn: &Connection, sql: &str) -> Result<usize> {
    let expected = Connection::open_in_memory()?;
    harden(&expected)?;
    expected.execute(sql, [])?;
    let table: String = expected.query_row(
        "SELECT name FROM sqlite_schema WHERE type='table' AND name NOT LIKE 'sqlite_%'",
        [],
        |r| r.get(0),
    )?;
    let want = schema(&expected, &table)?;
    if !want.strict {
        return Err(bad("", "expected STRICT table"));
    }
    let trimmed = sql.trim_start();
    let after_create = trimmed
        .find(char::is_whitespace)
        .ok_or_else(|| unavailable("invalid CREATE"))?;
    let after_table = trimmed[after_create..].trim_start();
    let after_table = after_table[5..].trim_start();
    let safe = if after_table
        .to_ascii_uppercase()
        .starts_with("IF NOT EXISTS ")
    {
        sql.to_string()
    } else {
        format!("CREATE TABLE IF NOT EXISTS {after_table}")
    };
    conn.execute(&safe, [])?;
    let got = schema(conn, &table)?;
    for i in 0..want.columns.len().max(got.columns.len()) {
        let name = want
            .columns
            .get(i)
            .or_else(|| got.columns.get(i))
            .map(|c| c.name.as_str())
            .unwrap_or(&table);
        if want.columns.get(i) != got.columns.get(i) {
            return Err(bad(name, "schema mismatch"));
        }
        if want.defs.get(i) != got.defs.get(i) {
            return Err(bad(name, "constraint mismatch"));
        }
    }
    if want.defs != got.defs || !got.strict {
        return Err(bad("", "schema mismatch (constraints or STRICT)"));
    }
    Ok(0)
}

#[cfg(test)]
mod tests {
    thread_local! {
        /// What another process does between the hold and SQLite's open (D-2106).
        static BETWEEN: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn between_hold_and_open() {
        if let Some(swap) = BETWEEN.with(|b| b.borrow_mut().take()) { swap() }
    }

    /// D-2106: with `sub` a real directory inside the root, `sub` (or the database's own name) becomes a link to a
    /// directory outside it after the walk holds the file and before SQLite's open, on the first open and on a later
    /// connect, with and without a database outside. Nothing outside is made or changed, and the open fails. (The
    /// reviewer's swap, made inside SQLite's own open after it has resolved the path, cannot be placed by a hook: the
    /// racing probe in the pull request and D-2107 cover it.)
    #[cfg(unix)]
    #[test]
    fn a_link_swapped_in_during_the_open_makes_and_writes_nothing_outside() {
        use crate::test_capabilities::Folder;
        for (case, planted, swap_last) in [("parent, nothing outside", false, false), ("parent, a database outside", true, false),
                                           ("last name, a database outside", true, true), ("parent, later connect", true, false)] {
            let (root, outside) = (Folder::new().unwrap(), Folder::new().unwrap());
            let sub = root.path().join("sub");
            std::fs::create_dir(&sub).unwrap();
            let target = outside.path().join("db");
            if planted {
                let c = Connection::open(&target).unwrap();
                c.execute_batch("PRAGMA journal_mode=DELETE; CREATE TABLE marker(v); INSERT INTO marker VALUES(1);").unwrap();
            }
            let before: Option<Vec<u8>> = std::fs::read(&target).ok();
            let path = sub.join("db");
            let later = case.ends_with("later connect");
            let database = if later { Some(Database::open(&path).unwrap()) } else { None };
            let (s, o, t, p) = (sub.clone(), outside.path().to_path_buf(), target.clone(), path.clone());
            BETWEEN.with(|b| *b.borrow_mut() = Some(Box::new(move || {
                if swap_last {
                    let _ = std::fs::remove_file(&p);
                    std::os::unix::fs::symlink(&t, &p).unwrap();
                } else {
                    std::fs::rename(&s, s.with_extension("real")).unwrap();
                    std::os::unix::fs::symlink(&o, &s).unwrap();
                }
            })));
            let result = match &database { Some(d) => d.connect().map(|_| ()), None => Database::open(&path).map(|_| ()) };
            assert_eq!(result.map_err(|e| (e.kind, e.detail)), Err((ErrorKind::Unavailable, "unable to open database file".into())), "{case}");
            let mut names: Vec<_> = std::fs::read_dir(outside.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            assert_eq!(names, if planted { vec!["db"] } else { Vec::<&str>::new() }, "{case}: nothing made outside");
            assert_eq!(std::fs::read(&target).ok(), before, "{case}: the database outside is unchanged");
            if let Some(d) = database { assert!(!d.reachable(), "{case}") }
        }
    }

    /// D-1857: two connections to one database open at once: one that stops between holding the file and SQLite's open
    /// keeps no other from opening and querying.
    #[test]
    fn two_connections_open_at_once() {
        use std::sync::mpsc::channel;
        use std::time::Duration;
        let root = crate::test_capabilities::Folder::new().unwrap();
        let database = Database::open(root.path().join("at-once.db")).unwrap();
        let (paused_tx, paused) = channel();
        let (release, release_rx) = channel::<()>();
        let first = database.clone();
        let held = std::thread::spawn(move || {
            BETWEEN.with(|b| *b.borrow_mut() = Some(Box::new(move || {
                paused_tx.send(()).unwrap();
                // waits for the other connection, or for the test to give up on it
                let _ = release_rx.recv_timeout(Duration::from_secs(60));
            })));
            first.connect().and_then(|db| db.query("SELECT 1 AS one", &[])).is_ok()
        });
        paused.recv_timeout(Duration::from_secs(60)).expect("the first connection reached its open");
        let (done_tx, done) = channel();
        let second = database.clone();
        std::thread::spawn(move || { let _ = done_tx.send(second.connect().and_then(|db| db.query("SELECT 1 AS one", &[])).is_ok()); });
        let opened = done.recv_timeout(Duration::from_secs(30));
        release.send(()).unwrap();
        assert_eq!(opened, Ok(true), "the second connection opened and queried while the first was part-way through its open");
        assert!(held.join().unwrap());
    }

    /// D-2106: only `Sqlite.open` makes the file, through the walk; a later `connect` never makes one, and a file that
    /// is not regular, or a link, is refused.
    #[cfg(unix)]
    #[test]
    fn the_database_file_is_made_by_the_walk_alone() {
        let root = crate::test_capabilities::Folder::new().unwrap();
        let path = root.path().join("made.db");
        let database = Database::open(&path).unwrap();
        assert!(std::fs::symlink_metadata(&path).unwrap().file_type().is_file());
        std::fs::remove_file(&path).unwrap();
        assert!(database.connect().is_err() && !path.exists(), "connect never makes the file");
        std::os::unix::fs::symlink(root.path().join("elsewhere.db"), &path).unwrap();
        assert!(Database::open(&path).is_err() && !root.path().join("elsewhere.db").exists(), "a link is refused, never followed");
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(Database::open(&path).is_err(), "a directory is no database file");
        assert!(Database::open(root.path().join("missing/x.db")).is_err());
    }

    #[test]
    fn request_deadline_interrupts_work_and_preserves_rollback() {
        use std::time::Instant;
        let directory = std::env::temp_dir().join(format!("fortis-deadline-{}",std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        // resolved, as the FileSystem adapter gives Database::open a path (macOS: /var is /private/var; D-2227)
        let directory = directory.canonicalize().unwrap();
        let database=Database::open(directory.join("data.db")).unwrap();
        let db=database.connect().unwrap();
        db.execute("CREATE TABLE items(id INTEGER) STRICT", &[]).unwrap();
        let mut tx=db.begin().unwrap();tx.execute("INSERT INTO items VALUES(1)",&[]).unwrap();
        {
            let _guard=crate::request_limits::activate(Some(Instant::now()-Duration::from_secs(1)));
            assert!(matches!(database.connect(),Err(DataError {kind:ErrorKind::Busy,..})));
            assert_eq!(db.query("SELECT 1",&[]).unwrap_err().kind,ErrorKind::Busy);
            assert_eq!(tx.query("SELECT 1",&[]).unwrap_err().kind,ErrorKind::Busy);
            assert_eq!(tx.commit().unwrap_err().kind,ErrorKind::Busy);
            tx.rollback().unwrap();
        }
        assert_eq!(db.query("SELECT count(*) AS n FROM items",&[]).unwrap(),vec!["{\"n\":0}"]);
        {
            let _guard=crate::request_limits::activate(Some(Instant::now()+Duration::from_millis(30)));
            let error=db.query("WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<100000000) SELECT sum(x) AS total FROM n",&[]).unwrap_err();
            assert_eq!(error.kind,ErrorKind::Busy);
            assert_eq!(error.detail,"request deadline passed");
        }
        assert_eq!(db.query("SELECT 1 AS n",&[]).unwrap(),vec!["{\"n\":1}"]);
        drop(tx);drop(db);drop(database);std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn shared_sql_metadata_whitespace() {
        for row in fortis_testkit::read_cases("data/sql_metadata.json") {
            assert_eq!(super::statement(row.input.as_str().unwrap()).unwrap().sql,
                row.expect.as_str().unwrap(), "{}", row.name);
        }
    }
    use super::*;

    /// One list of the kit's tables, read from their declarations (deep review P1-5); the PostgreSQL declarations
    /// name tables in it too.
    #[test]
    fn the_kit_tables_are_read_from_their_declarations() {
        assert_eq!(kit_tables(), ["fortis_migrations", "fortis_sessions", "fortis_openid_flows"]);
        #[allow(unused_mut)]
        let mut declared = vec![sessions::POSTGRES_TABLE];
        #[cfg(feature = "postgres")]
        declared.push(migrations::POSTGRES_TABLE);
        for sql in declared {
            assert!(kit_tables().iter().any(|k| sql.starts_with(&format!("CREATE TABLE IF NOT EXISTS {k}("))), "{sql}");
        }
    }

    #[test]
    fn external_rollback_is_detected_before_operations() {
        for operation in ["query", "execute", "commit", "rollback", "abandon"] {
            let db = Db(Arc::new(Mutex::new(State {
                conn: Link::Sqlite(Connection::open_in_memory().unwrap()),
                live: false,
                broken: false,
                aborted: false,
            })), Engine::Sqlite);
            let mut tx = db.begin().unwrap();
            db.0.lock().unwrap().sqlite().unwrap().execute_batch("ROLLBACK").unwrap();
            let expected = unavailable("transaction aborted by SQLite");
            match operation {
                "query" => {
                    assert_eq!(tx.query("SELECT 1", &[]).unwrap_err(), expected);
                    tx.rollback().unwrap();
                }
                "execute" => {
                    assert_eq!(tx.execute("SELECT 1", &[]).unwrap_err(), expected);
                    tx.rollback().unwrap();
                }
                "commit" => assert_eq!(tx.commit().unwrap_err(), expected),
                "rollback" => tx.rollback().unwrap(),
                _ => tx.abandon(),
            }
            assert!(tx.done);
            assert!(tx.take_cleanup_errors().is_empty());
            assert_eq!(db.query("SELECT 1 AS n", &[]).unwrap(), vec!["{\"n\":1}"]);
        }
    }
    #[test]
    fn failed_statement_with_live_transaction_can_be_recovered() {
        let conn = Connection::open_in_memory().unwrap();
        harden(&conn).unwrap();
        assert!(conn.db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE).unwrap());
        assert_eq!(
            conn.limit(Limit::SQLITE_LIMIT_LENGTH).unwrap(),
            1_000_000_000
        );
        assert_eq!(conn.limit(Limit::SQLITE_LIMIT_TRIGGER_DEPTH).unwrap(), 1000);
        assert_eq!(
            conn.query_row("PRAGMA cell_size_check", [], |r| r.get::<_, i32>(0))
                .unwrap(),
            1
        );
        let db = Db(Arc::new(Mutex::new(State {
            conn: Link::Sqlite(conn),
            live: false,
            broken: false,
            aborted: false,
        })), Engine::Sqlite);
        db.execute("CREATE TABLE items(id INTEGER PRIMARY KEY) STRICT", &[])
            .unwrap();
        let mut tx = db.begin().unwrap();
        tx.execute("INSERT INTO items VALUES(1)", &[]).unwrap();
        assert_eq!(
            tx.execute("INSERT INTO items VALUES(1)", &[])
                .unwrap_err()
                .kind,
            ErrorKind::Conflict
        );
        assert!(db.0.lock().unwrap().in_transaction());
        tx.execute("INSERT INTO items VALUES(2)", &[]).unwrap();
        tx.rollback().unwrap();
        assert!(db.query("SELECT * FROM items", &[]).unwrap().is_empty());
    }
    #[test]
    fn database_trace_labels_never_include_values() {
        for (sql, operation, collection) in [
            (r#"SELECT "id" FROM "orders" WHERE "id" = ?"#, "SELECT", "orders"),
            (r#"INSERT INTO "orders" ("value") VALUES(?)"#, "INSERT", "orders"),
            (r#"UPDATE "orders" SET "value" = ?"#, "UPDATE", "orders"),
            (r#"DELETE FROM "orders" WHERE "id" = ?"#, "DELETE", "orders"),
            (r#"CREATE TABLE IF NOT EXISTS "orders" (id INTEGER)"#, "CREATE", "orders"),
            ("SELECT 1 AS ready", "SELECT", ""),
            ("SELECT 'PRIVATE FROM hidden'", "SELECT", ""),
            ("SELECT 'PRIVATE FROM hidden", "SELECT", ""),
            ("SELECT 'PRIVATE '' FROM hidden' FROM orders", "SELECT", "orders"),
            (r#"SELECT * FROM "invalid PRIVATE table""#, "SELECT", ""),
            (r#"SELECT * FROM "orders""PRIVATE"""#, "SELECT", ""),
            ("/*fortis.data {private metadata}*/ SELECT * FROM orders", "SELECT", "orders"),
            ("/*fortis.data unterminated PRIVATE FROM hidden", "OTHER", ""),
            ("", "OTHER", ""), ("ATTACH 'PRIVATE'", "OTHER", ""),
        ] {
            assert_eq!(trace_labels(sql), (operation.into(), collection.into()), "{sql}");
        }
    }
    #[test]
    fn database_operations_record_histograms_for_success_refusal_and_cleanup() {
        struct Temporary(PathBuf);
        impl Drop for Temporary { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let temp = Temporary(std::env::temp_dir().join(format!("fortis-data-tracing-{}-{nonce}", std::process::id())));
        std::fs::create_dir(&temp.0).unwrap();
        // resolved, as the FileSystem adapter gives Database::open a path (macOS: /var is /private/var; D-2227)
        let temp = Temporary(temp.0.canonicalize().unwrap());
        let migrations = temp.0.join("migrations"); std::fs::create_dir(&migrations).unwrap();
        let database = Database::open(temp.0.join("PRIVATE_PATH.db")).unwrap();
        assert_eq!(database.migrate(&migrations).unwrap(), 0);
        assert!(database.reachable());
        let db = database.connect().unwrap();
        db.execute("CREATE TABLE tracing_test(id INTEGER PRIMARY KEY, value TEXT) STRICT", &[]).unwrap();
        db.execute("INSERT INTO tracing_test VALUES(?, ?)", &["1".into(), "\"PRIVATE_PARAMETER\"".into()]).unwrap();
        assert_eq!(db.query("SELECT id FROM tracing_test", &[]).unwrap(), vec!["{\"id\":1}"]);
        let mut tx = db.begin().unwrap();
        tx.execute("INSERT INTO tracing_test VALUES(?, ?)", &["2".into(), "\"PRIVATE_PARAMETER\"".into()]).unwrap();
        assert_eq!(tx.query("SELECT id FROM tracing_test ORDER BY id", &[]).unwrap().len(), 2);
        assert!(db.query("SELECT id FROM tracing_test", &[]).is_err());
        tx.commit().unwrap();
        assert!(tx.commit().is_err());
        let mut tx = db.begin().unwrap(); tx.rollback().unwrap();
        drop(db.begin().unwrap()); // implicit rollback is instrumented through the same method.
        let exposition = crate::metrics::registry().exposition();
        for (operation, collection) in [("CONNECT", ""), ("MIGRATE", ""), ("REACHABLE", ""), ("BEGIN", ""), ("COMMIT", ""), ("ROLLBACK", ""), ("CREATE", "tracing_test"), ("INSERT", "tracing_test"), ("SELECT", "tracing_test")] {
            assert!(exposition.contains(&format!("db_client_operation_duration_seconds_count{{system=\"sqlite\",operation=\"{operation}\",collection=\"{collection}\"}}")), "missing {operation}: {exposition}");
        }
        assert!(!exposition.contains("PRIVATE_PARAMETER") && !exposition.contains("PRIVATE_PATH"));
    }

}
