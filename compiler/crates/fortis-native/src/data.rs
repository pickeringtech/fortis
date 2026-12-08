//! Typed adapters for the data kit. Path authority is the ordinary FileSystem resolver's.
use crate::{failure::{Dyn, Failure}, Outcome};
use fortis_runtime::data as host;

pub fn failure(e: host::DataError) -> Failure {
    if e.kind == host::ErrorKind::MigrationMismatch { return Failure::new("data.migration_mismatch", ""); }
    let code = match e.kind { host::ErrorKind::Busy => "data.busy", host::ErrorKind::Conflict => "data.conflict", host::ErrorKind::BadRow => "data.bad_row", host::ErrorKind::Unavailable => "data.unavailable", host::ErrorKind::MigrationMismatch => "data.migration_mismatch" };
    let mut f = Failure::new(code, "").with("message", Dyn::Str(e.detail));
    if e.kind == host::ErrorKind::BadRow {
        f = f.with("column", Dyn::Str(e.column));
        f.message = "${column}: ${message}".into();
    } else { f.message = "${message}".into(); }
    f
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Database(pub(crate) host::Database);
#[derive(Debug)]
pub struct Db(host::Db);
#[derive(Debug)]
pub struct Tx(host::Tx);

pub fn open(files: &crate::host::FileSystem, path: &str) -> Outcome<Database> {
    if path.is_empty() || path == ":memory:" || path.contains('\0') { return Err(Failure::new("path.invalid", "").with("text", Dyn::Str(path.into()))); }
    let path = crate::host::Path::parse(path)?;
    let full = files.resolve(&path)?;
    host::Database::open(full).map(Database).map_err(failure)
}
impl Database {
    pub fn migrate(&self, files: &crate::host::FileSystem, directory: &str) -> Outcome<i64> {
        let path = files.resolve(&crate::host::Path::parse(directory)?)?;
        self.0.migrate(std::path::Path::new(&path)).map(|n| n as i64).map_err(failure)
    }
    pub fn connect(&self) -> Outcome<Db> { self.0.connect().map(Db).map_err(failure) }
    pub fn reachable(&self) -> bool { self.0.reachable() }
}
impl Db {
    pub fn create_sessions(&self) -> Outcome<()> { self.0.execute(host::sessions::TABLE, &[]).map(|_| ()).map_err(failure) }
    pub fn transaction(&self) -> Outcome<Tx> { self.0.begin().map(Tx).map_err(failure) }
}
impl Tx {
    fn report_cleanup(&mut self) {
        let _cleanup = crate::records::CleanupDepth::enter();
        for e in self.0.take_cleanup_errors() { crate::records::report(&failure(e), "cleanup"); }
    }
    pub fn commit(mut self) -> Outcome<()> {
        let result = self.0.commit().map_err(failure);
        self.report_cleanup();
        result
    }
    pub fn rollback(mut self) { self.0.abandon(); self.report_cleanup(); }
    pub fn abandon(self) { self.rollback(); }
}
impl Drop for Tx {
    fn drop(&mut self) { self.0.abandon(); self.report_cleanup(); }
}

/// The private elaboration boundary; never exported as application raw SQL.
pub trait Connection {
    fn execute(&self, _statement: &str, _params: &[String]) -> Outcome<i64> { Err(unsupported_connection()) }
    fn query(&self, _statement: &str, _params: &[String]) -> Outcome<Vec<String>> { Err(unsupported_connection()) }
}
fn unsupported_connection() -> Failure {
    failure(host::DataError { kind: host::ErrorKind::Unavailable,
        detail: "connection has no database adapter".into(), column: String::new() })
}
macro_rules! connection {
    ($ty:ty) => { impl Connection for $ty {
        fn execute(&self, statement: &str, params: &[String]) -> Outcome<i64> { self.0.execute(statement, params).map(|n| n as i64).map_err(failure) }
        fn query(&self, statement: &str, params: &[String]) -> Outcome<Vec<String>> { self.0.query(statement, params).map_err(failure) }
    }};
}
connection!(Db);
connection!(Tx);
pub fn execute<C: Connection + ?Sized>(conn: &C, statement: &str, params: &[String]) -> Outcome<i64> { conn.execute(statement, params) }
pub fn query<C: Connection + ?Sized>(conn: &C, statement: &str, params: &[String]) -> Outcome<Vec<String>> { conn.query(statement, params) }


// Generated aggregate support needs these even when a class never displays or compares itself.
// No host path or engine state is part of an opaque authority's display.
impl crate::Show for Database { fn show(&self) -> String { "Database()".into() } }
impl crate::Show for Db { fn show(&self) -> String { "Db()".into() } }
impl crate::Show for Tx { fn show(&self) -> String { "Tx()".into() } }
impl PartialEq for Db { fn eq(&self, other: &Self) -> bool { std::ptr::eq(self, other) } }
impl PartialEq for Tx { fn eq(&self, other: &Self) -> bool { std::ptr::eq(self, other) } }
