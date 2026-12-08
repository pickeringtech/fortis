//! The service's SQLite work. Each request opens its own connection, with what Fortis's data kit does for every
//! connection (fortis-runtime's `Database::connect`): the file must be a regular file and not a link, the same open
//! flags, a progress handler that stops a statement once the request's deadline has passed (no deadline is configured
//! here, as none is for the Fortis service, so it only checks), the busy timeout, the same settings and WAL. It runs
//! the statements the Fortis model generates for the same operation, in the same order (without the kit's
//! `/*fortis.data ...*/` type-hint comment), observes each operation in the registry under the label the kit gives it,
//! and checks every row it reads against the model's refinements, as the generated model decodes it.
//!
//! What the kit does that this does not copy, because it is the kit's own cost rather than the work: it labels each
//! statement by tokenising its SQL (the labels here are static), holds one lock across every connection's opening,
//! resets the busy timeout before each statement, and converts rows through its value text.

use crate::metrics::Registry;
use rusqlite::{limits::Limit, params, Connection, ErrorCode, OpenFlags, OptionalExtension};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const CREATE_TABLE: &str = r#"CREATE TABLE IF NOT EXISTS "items" ("id" INTEGER NOT NULL PRIMARY KEY, "name" TEXT NOT NULL, "stock" INTEGER NOT NULL) STRICT"#;
pub const FIND: &str = r#"SELECT "id" AS "id", "name" AS "name", "stock" AS "stock" FROM "items" WHERE "id" = ? ORDER BY "id" LIMIT 1"#;
pub const COUNT: &str = r#"SELECT COUNT(*) AS "count" FROM (SELECT "id" FROM "items" ORDER BY "id" LIMIT ?)"#;
pub const CREATE: &str = r#"INSERT INTO "items" ("name", "stock") VALUES (?, ?) RETURNING "id" AS "id", "name" AS "name", "stock" AS "stock""#;
pub const SAVE: &str = r#"UPDATE "items" SET "name" = ?, "stock" = ? WHERE "id" = ?"#;
pub const DELETE: &str = r#"DELETE FROM "items" WHERE "id" = ?"#;

const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

thread_local! {
    /// The running request's deadline, which the progress handler reads (the host's `request_limits`); the service
    /// configures none.
    static DEADLINE: Cell<Option<Instant>> = const { Cell::new(None) };
}

fn deadline_passed() -> bool {
    DEADLINE.with(|d| d.get().is_some_and(|t| Instant::now() >= t))
}

/// A data failure, as the service maps it: `Busy` and `Unavailable` are 503, `Conflict` 409, `BadRow` 500.
#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    Busy,
    Conflict,
    Unavailable,
    /// a stored row outside the model's refinements, with the decoder's detail
    BadRow(String),
}

impl Failure {
    pub fn code(&self) -> &'static str {
        match self {
            Failure::Busy => "data.busy",
            Failure::Conflict => "data.conflict",
            Failure::Unavailable => "data.unavailable",
            Failure::BadRow(_) => "data.bad_row",
        }
    }

    pub fn status(&self) -> u16 {
        match self {
            Failure::Conflict => 409,
            Failure::BadRow(_) => 500,
            _ => 503,
        }
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::InvalidColumnType(_, _, t) => Failure::BadRow(format!("expected a value, found {t}")),
            rusqlite::Error::FromSqlConversionFailure(..) => Failure::BadRow("invalid value".into()),
            e => match e.sqlite_error_code() {
                Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => Failure::Busy,
                Some(ErrorCode::ConstraintViolation) => Failure::Conflict,
                _ => Failure::Unavailable,
            },
        }
    }
}

pub type Item = (i64, String, i64);

/// A row as the model decodes it: `id` is `Int<1..>`, `name` `String<scalars: 1..40>`, `stock` `Int<0..1000000>`,
/// checked in declaration order; the detail is the decoder's.
pub fn checked(item: Item) -> Result<Item, Failure> {
    if item.0 < 1 {
        return Err(Failure::BadRow("integer outside 1..".into()));
    }
    let scalars = item.1.chars().count();
    if !(1..=40).contains(&scalars) {
        return Err(Failure::BadRow(format!("string of {scalars} scalars outside 1..40")));
    }
    if !(0..=1_000_000).contains(&item.2) {
        return Err(Failure::BadRow("integer outside 0..1000000".into()));
    }
    Ok(item)
}

#[derive(Clone)]
pub struct Store {
    path: PathBuf,
    metrics: Arc<Registry>,
}

impl Store {
    /// What the Fortis service does when it starts (`Sqlite.open`, then `database.connect()` and
    /// `Item.createTable`): open the file (creating it when missing) and check it, then connect and create the table
    /// when it is missing.
    pub fn open(path: &Path, metrics: Arc<Registry>) -> Result<Store, Failure> {
        let store = Store { path: path.to_path_buf(), metrics };
        drop(store.connect(true)?);
        let conn = store.connect(false)?;
        {
            let _op = store.metrics.operation("CREATE", "items");
            conn.execute(CREATE_TABLE, [])?;
        }
        drop(conn);
        Ok(store)
    }

    pub fn connect(&self, create: bool) -> Result<Connection, Failure> {
        let _op = self.metrics.operation("CONNECT", "");
        if deadline_passed() {
            return Err(Failure::Busy);
        }
        match std::fs::symlink_metadata(&self.path) {
            Ok(meta) if meta.file_type().is_file() => {}
            Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err(Failure::Unavailable),
        }
        let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        if create {
            flags |= OpenFlags::SQLITE_OPEN_CREATE;
        }
        let mut conn = Connection::open_with_flags(&self.path, flags)?;
        conn.progress_handler(100, Some(deadline_passed))?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.pragma_update(None, "trusted_schema", false)?;
        conn.pragma_update(None, "cell_size_check", true)?;
        conn.set_limit(Limit::SQLITE_LIMIT_LENGTH, 1_000_000_000)?;
        conn.set_limit(Limit::SQLITE_LIMIT_TRIGGER_DEPTH, 1000)?;
        conn.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)?;
        conn.pragma_update(None, "foreign_keys", true)?;
        let mode: String = conn.query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            return Err(Failure::Unavailable);
        }
        Ok(conn)
    }

    fn find(&self, conn: &Connection, id: i64) -> Result<Option<Item>, Failure> {
        let row = {
            let _op = self.metrics.operation("SELECT", "items");
            conn.query_row(FIND, params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?
        };
        row.map(checked).transpose()
    }

    pub fn read(&self, id: i64) -> Result<Option<Item>, Failure> {
        self.find(&self.connect(false)?, id)
    }

    pub fn count(&self) -> Result<i64, Failure> {
        let conn = self.connect(false)?;
        let _op = self.metrics.operation("SELECT", "");
        Ok(conn.query_row(COUNT, params![-1i64], |r| r.get(0))?)
    }

    pub fn create(&self, name: &str, stock: i64) -> Result<Item, Failure> {
        let conn = self.connect(false)?;
        let row = {
            let _op = self.metrics.operation("INSERT", "items");
            conn.query_row(CREATE, params![name, stock], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        };
        checked(row)
    }

    /// `None` when there is no item with this ID; a save that changes no row is a conflict, as the kit's is.
    pub fn update(&self, id: i64, name: String, stock: i64) -> Result<Option<Item>, Failure> {
        let conn = self.connect(false)?;
        if self.find(&conn, id)?.is_none() {
            return Ok(None);
        }
        let changed = {
            let _op = self.metrics.operation("UPDATE", "items");
            conn.execute(SAVE, params![name, stock, id])?
        };
        if changed != 1 {
            return Err(Failure::Conflict);
        }
        Ok(Some((id, name, stock)))
    }

    /// `false` when there is no item with this ID; a delete that removes no row is a conflict.
    pub fn delete(&self, id: i64) -> Result<bool, Failure> {
        let conn = self.connect(false)?;
        if self.find(&conn, id)?.is_none() {
            return Ok(false);
        }
        let changed = {
            let _op = self.metrics.operation("DELETE", "items");
            conn.execute(DELETE, params![id])?
        };
        if changed != 1 {
            return Err(Failure::Conflict);
        }
        Ok(true)
    }

    /// The effective settings of a connection this service opens, as JSON: what the apparatus compares across the
    /// implementations before it measures (and, the library being the one Fortis's runtime links, Fortis's too).
    pub fn probe(&self) -> Result<String, Failure> {
        let conn = self.connect(false)?;
        let mut out = String::from("{\"implementation\": \"rust\"");
        let version: String = conn.query_row("SELECT sqlite_version()", [], |r| r.get(0))?;
        out.push_str(&format!(", \"sqlite_version\": \"{version}\""));
        for pragma in ["synchronous", "journal_mode", "wal_autocheckpoint", "cache_size", "page_size", "busy_timeout", "foreign_keys", "trusted_schema", "cell_size_check", "temp_store", "mmap_size"] {
            let value: rusqlite::types::Value = conn.query_row(&format!("PRAGMA {pragma}"), [], |r| r.get(0))?;
            let text = match value {
                rusqlite::types::Value::Integer(n) => n.to_string(),
                rusqlite::types::Value::Text(t) => format!("\"{t}\""),
                _ => "null".into(),
            };
            out.push_str(&format!(", \"{pragma}\": {text}"));
        }
        let mut stmt = conn.prepare("PRAGMA compile_options")?;
        let options: Vec<String> = stmt.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<_, _>>()?;
        out.push_str(&format!(", \"compile_options\": [{}]}}", options.iter().map(|o| format!("\"{o}\"")).collect::<Vec<_>>().join(", ")));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("crud-reference-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("crud.db")
    }

    fn open(path: &Path) -> Result<Store, Failure> {
        Store::open(path, Arc::new(Registry::new()))
    }

    #[test]
    fn every_operation_round_trips_through_one_file() {
        let path = scratch("ops");
        let store = open(&path).unwrap();
        assert_eq!(store.count(), Ok(0));
        let made = store.create("tea", 5).unwrap();
        assert_eq!(made, (1, "tea".into(), 5));
        assert_eq!(store.read(1), Ok(Some(made)));
        assert_eq!(store.update(1, "coffee".into(), 7), Ok(Some((1, "coffee".into(), 7))));
        assert_eq!(store.read(1), Ok(Some((1, "coffee".into(), 7))));
        assert_eq!(store.update(2, "x".into(), 1), Ok(None));
        assert_eq!(store.count(), Ok(1));
        assert_eq!(store.delete(1), Ok(true));
        assert_eq!(store.delete(1), Ok(false));
        assert_eq!(store.read(1), Ok(None));
        let mode: String = Connection::open(&path).unwrap().query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(mode, "wal");
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_reopened_file_keeps_its_rows_and_table() {
        let path = scratch("reopen");
        open(&path).unwrap().create("tea", 5).unwrap();
        assert_eq!(open(&path).unwrap().count(), Ok(1));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_missing_file_is_unavailable_after_opening() {
        let path = scratch("missing");
        let store = open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(store.count(), Err(Failure::Unavailable));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_link_is_refused_as_the_kit_refuses_it() {
        let path = scratch("link");
        open(&path).unwrap();
        let link = path.with_file_name("link.db");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert_eq!(open(&link).err(), Some(Failure::Unavailable));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn stored_rows_outside_the_model_are_bad_rows() {
        let path = scratch("bad");
        let store = open(&path).unwrap();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(r#"INSERT INTO "items" VALUES (1, '', 5), (2, 'ok', 1000001), (3, 'xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx', 1), (4, 'fine', 7)"#).unwrap();
        assert_eq!(store.read(1), Err(Failure::BadRow("string of 0 scalars outside 1..40".into())));
        assert_eq!(store.read(2), Err(Failure::BadRow("integer outside 0..1000000".into())));
        assert_eq!(store.read(3), Err(Failure::BadRow("string of 41 scalars outside 1..40".into())));
        assert_eq!(store.update(1, "a".into(), 1), Err(Failure::BadRow("string of 0 scalars outside 1..40".into())));
        assert_eq!(store.delete(2), Err(Failure::BadRow("integer outside 0..1000000".into())));
        assert_eq!(store.read(4), Ok(Some((4, "fine".into(), 7))));
        assert_eq!((Failure::BadRow(String::new()).status(), Failure::BadRow(String::new()).code()), (500, "data.bad_row"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn every_operation_is_observed_as_the_kit_labels_it() {
        let path = scratch("observed");
        let metrics = Arc::new(Registry::new());
        let store = Store::open(&path, metrics.clone()).unwrap();
        store.create("tea", 5).unwrap();
        store.read(1).unwrap();
        store.update(1, "t".into(), 1).unwrap();
        store.count().unwrap();
        store.delete(1).unwrap();
        let text = metrics.exposition();
        let count = |op: &str, table: &str| {
            let key = format!("db_client_operation_duration_seconds_count{{system=\"sqlite\",operation=\"{op}\",collection=\"{table}\"}} ");
            text.lines().find_map(|l| l.strip_prefix(&key)).map(|n| n.parse::<u64>().unwrap())
        };
        // the start's two connections and its CREATE, then one connection per call
        assert_eq!(count("CONNECT", ""), Some(7));
        assert_eq!(count("CREATE", "items"), Some(1));
        assert_eq!(count("INSERT", "items"), Some(1));
        assert_eq!(count("SELECT", "items"), Some(3));
        assert_eq!(count("UPDATE", "items"), Some(1));
        assert_eq!(count("SELECT", ""), Some(1));
        assert_eq!(count("DELETE", "items"), Some(1));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn the_probe_reports_the_effective_settings() {
        let path = scratch("probe");
        let text = open(&path).unwrap().probe().unwrap();
        for part in ["\"synchronous\": 2", "\"journal_mode\": \"wal\"", "\"busy_timeout\": 5000", "\"foreign_keys\": 1", "\"trusted_schema\": 0", "\"cell_size_check\": 1"] {
            assert!(text.contains(part), "{part} in {text}");
        }
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn failures_map_to_the_service_statuses() {
        assert_eq!((Failure::Busy.status(), Failure::Busy.code()), (503, "data.busy"));
        assert_eq!((Failure::Conflict.status(), Failure::Conflict.code()), (409, "data.conflict"));
        assert_eq!((Failure::Unavailable.status(), Failure::Unavailable.code()), (503, "data.unavailable"));
        assert_eq!(checked((1, "é".repeat(40), 1_000_000)), Ok((1, "é".repeat(40), 1_000_000)));
        assert_eq!(checked((0, "a".into(), 1)), Err(Failure::BadRow("integer outside 1..".into())));
    }
}
