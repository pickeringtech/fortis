//! Numbered immutable migrations, each committed with its ledger entry (X-1011).
use super::*;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

pub(super) const TABLE: &str = "CREATE TABLE IF NOT EXISTS fortis_migrations(number INTEGER PRIMARY KEY, name TEXT NOT NULL, checksum TEXT NOT NULL, applied_at INTEGER NOT NULL) STRICT";
struct File { number: i64, name: String, checksum: String, sql: String }
fn mismatch() -> DataError {
    DataError { kind: ErrorKind::MigrationMismatch, detail: String::new(), column: String::new() }
}
/// A migration file's name: its number, its name without an engine, and the engine it is for (None: both).
/// `NNNN_name.sql`, `NNNN_name.postgres.sql` or `NNNN_name.sqlite.sql`, the name of ASCII letters, digits and `_`
/// (Platform 5.3; P-Q3, the owner's decision of 9 December).
pub fn file_name(name: &str) -> Option<(i64, String, Option<Engine>)> {
    let stem = name.strip_suffix(".sql")?;
    let (stem, engine) = if let Some(s) = stem.strip_suffix(".postgres") { (s, Some(Engine::Postgres)) }
        else if let Some(s) = stem.strip_suffix(".sqlite") { (s, Some(Engine::Sqlite)) }
        else { (stem, None) };
    let b = stem.as_bytes();
    if b.len() < 6 || !b[..4].iter().all(u8::is_ascii_digit) || b[4] != b'_' || !b[5..].iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_') {
        return None;
    }
    Some((stem[..4].parse().ok()?, format!("{stem}.sql"), engine))
}

/// Which file of a folder's names runs on `engine` for each number, in order: for each number the folder holds
/// either one plain file, or one or two engine files that share one name; the number's file is its own engine's if
/// there is one, else the plain one, and a number with only the other engine's file is a gap. Anything else, and a
/// gap, is a mismatch on every engine. Returns, for each number from 1, the file's name in the folder and the name the
/// ledger records (without the engine).
pub fn select(names: &[String], engine: Engine) -> std::result::Result<Vec<(String, String)>, ()> {
    use std::collections::BTreeMap;
    #[derive(Default)]
    struct Number { plain: Vec<String>, engines: Vec<(Engine, String, String)> }
    let mut numbers: BTreeMap<i64, Number> = BTreeMap::new();
    for name in names.iter().filter(|n| n.ends_with(".sql")) {
        let (number, ledger, for_engine) = file_name(name).ok_or(())?;
        let entry = numbers.entry(number).or_default();
        match for_engine {
            None => entry.plain.push(name.clone()),
            Some(e) => entry.engines.push((e, ledger, name.clone())),
        }
    }
    let mut out = Vec::new();
    for (i, (number, n)) in numbers.into_iter().enumerate() {
        if number != i as i64 + 1 { return Err(()) }
        let chosen = match (n.plain.as_slice(), n.engines.as_slice()) {
            ([plain], []) => (plain.clone(), plain.clone()),
            ([], [(e, ledger, file)]) => if *e == engine { (file.clone(), ledger.clone()) } else { return Err(()) },
            ([], [(a, la, fa), (b, lb, fb)]) if a != b && la == lb => (if *a == engine { fa.clone() } else { fb.clone() }, la.clone()),
            _ => return Err(()),
        };
        out.push(chosen);
    }
    Ok(out)
}

/// The directory is reached through no link and held, listed through the held handle, and each file opened below it
/// as FileSystem's reads open one, a regular file only, so a link another process swaps into the path after the
/// FileSystem check cannot make it read migrations from outside the root (D-1785).
fn files(directory: &Path, engine: Engine) -> Result<Vec<File>> {
    use crate::test_capabilities::{self as confine, Refusal};
    let refused = |r: Refusal| unavailable(if r == Refusal::Unsupported { confine::UNSUPPORTED } else { "migration file unavailable" });
    let held = confine::open_dir(directory).map_err(refused)?;
    let mut entries = std::collections::BTreeMap::new();
    for entry in held.names().map_err(refused)? {
        entries.insert(entry.to_string_lossy().into_owned(), entry);
    }
    let names: Vec<String> = entries.keys().cloned().collect();
    let chosen = select(&names, engine).map_err(|()| mismatch())?;
    let mut files = Vec::new();
    for (i, (file, ledger)) in chosen.into_iter().enumerate() {
        let mut raw = Vec::new();
        std::io::Read::read_to_end(&mut held.read(&entries[&file]).map_err(refused)?, &mut raw).map_err(|_| unavailable("migration file unavailable"))?;
        let checksum = crate::telemetry::sha256(&raw).iter().map(|b| format!("{b:02x}")).collect();
        files.push(File { number: i as i64 + 1, name: ledger, checksum,
            sql: String::from_utf8(raw).map_err(|_| unavailable("migration file unavailable"))? });
    }
    Ok(files)
}
pub(super) fn authorizer(ctx: AuthContext<'_>) -> Authorization {
    use AuthAction::*;
    let table = match ctx.action {
        Transaction { .. } | Savepoint { .. } | Attach { .. } | Detach { .. } | Pragma { .. } | Unknown { .. } => return Authorization::Deny,
        CreateIndex { table_name, .. } | CreateTable { table_name } | CreateTempIndex { table_name, .. }
        | CreateTempTable { table_name } | CreateTempTrigger { table_name, .. } | CreateTrigger { table_name, .. }
        | Delete { table_name } | DropIndex { table_name, .. } | DropTable { table_name }
        | DropTempIndex { table_name, .. } | DropTempTable { table_name } | DropTempTrigger { table_name, .. }
        | DropTrigger { table_name, .. } | Insert { table_name } | Update { table_name, .. }
        | AlterTable { table_name, .. } | Analyze { table_name } | CreateVtable { table_name, .. }
        | DropVtable { table_name, .. } => Some(table_name),
        CreateView { view_name } | CreateTempView { view_name } | DropView { view_name }
        | DropTempView { view_name } => Some(view_name),
        _ => None,
    };
    if table.is_some_and(|s| kit_tables().iter().any(|k| s.eq_ignore_ascii_case(k))) { Authorization::Deny } else { Authorization::Allow }
}

/// What a migration may not add to the schema, as the schema shows it: the kit tables there are, and the triggers and
/// views whose SQL names one, compared case-insensitively whether quoted or not. SQLite authorises a trigger's body
/// only when a statement that fires it is prepared, and gives an `ALTER TABLE ... RENAME TO` its old name, so the
/// authorizer sees neither (X-1021; deep review P1-5). interpreter/data.py's `kit_schema` is the same.
fn kit_schema(conn: &Connection) -> Result<std::collections::BTreeSet<(String, String, String)>> {
    let kit = kit_tables();
    let mut statement = conn.prepare("SELECT type, lower(name), lower(coalesce(sql, '')) FROM (SELECT type,name,sql FROM sqlite_master \
        UNION ALL SELECT type,name,sql FROM sqlite_temp_master) WHERE type IN ('table','trigger','view')")?;
    let rows = statement.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)))?;
    let mut found = std::collections::BTreeSet::new();
    for row in rows {
        let (kind, name, sql) = row?;
        let kept = if kind == "table" { kit.contains(&name.as_str()) } else { kit.iter().any(|k| sql.contains(k)) };
        if kept { found.insert((kind, name, sql)); }
    }
    Ok(found)
}
impl Database {
    /// The backend has authorised this absolute directory with FileSystem.
    pub fn migrate(&self, directory: &Path) -> Result<usize> {
        let _operation = Operation::new(self.engine(), "MIGRATE", "");
        let files = files(directory, self.engine())?;
        #[cfg(feature = "postgres")]
        if self.engine() == Engine::Postgres { return self.migrate_postgres(&files) }
        let db = self.connect()?;
        let mut state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        let conn = state.sqlite()?;
        let mut applied = 0;
        loop {
            conn.execute_batch("BEGIN IMMEDIATE")?;
            let step = (|| -> Result<bool> {
                create_table(conn, TABLE)?;
                let rows: Vec<(i64, String, String)> = conn.prepare("SELECT number,name,checksum FROM fortis_migrations ORDER BY number")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
                if rows.len() > files.len() || rows.iter().zip(&files).any(|(r,f)| r.0 != f.number || r.1 != f.name || r.2 != f.checksum) { return Err(mismatch()); }
                let Some(file) = files.get(rows.len()) else { return Ok(false); };
                let before = kit_schema(conn)?;
                conn.authorizer(Some(authorizer))?;
                let result = conn.execute_batch(&file.sql);
                let cleared = conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
                result?; cleared?;
                if !kit_schema(conn)?.is_subset(&before) { return Err(unavailable("migration schema names a kit table")); }
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| unavailable("migration clock unavailable"))?.as_secs() as i64;
                conn.execute("INSERT INTO fortis_migrations VALUES(?1,?2,?3,?4)", rusqlite::params![file.number, file.name, file.checksum, now])?;
                Ok(true)
            })();
            match step {
                Ok(more) => {
                    if let Err(e) = conn.execute_batch("COMMIT") { let _ = conn.execute_batch("ROLLBACK"); let mut e: DataError = e.into();
                        if e.kind != ErrorKind::Busy { e.kind = ErrorKind::Unavailable; }
                        return Err(e); }
                    if !more { return Ok(applied); }
                    applied += 1;
                }
                Err(mut e) => {
                    if !conn.is_autocommit() { let _ = conn.execute_batch("ROLLBACK"); }
                    if !matches!(e.kind, ErrorKind::Busy | ErrorKind::MigrationMismatch) { e.kind = ErrorKind::Unavailable; }
                    return Err(e);
                }
            }
        }
    }
}

/// PostgreSQL's ledger, compared like a model's table (Platform 5.3).
#[cfg(feature = "postgres")]
pub const POSTGRES_TABLE: &str = "CREATE TABLE IF NOT EXISTS fortis_migrations(number bigint PRIMARY KEY, name text NOT NULL, checksum text NOT NULL, applied_at bigint NOT NULL)";
/// The advisory lock every migrator of a database takes, so two cannot apply a file twice ("fortismg").
#[cfg(feature = "postgres")]
pub const POSTGRES_LOCK: i64 = 0x666f_7274_6973_6d67;

#[cfg(feature = "postgres")]
impl Database {
    /// Each file in its own transaction (read committed: DDL needs no more) that first takes the advisory lock and
    /// compares the applied prefix again; the file is split and checked before anything of it runs, its statements
    /// run in turn, each leaving the file's transaction open, and a failing statement rolls the file back alone.
    fn migrate_postgres(&self, files: &[File]) -> Result<usize> {
        use super::postgres::Session;
        let db = self.connect()?;
        let mut state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        let Link::Postgres(session) = &mut state.conn else { return Err(unavailable("expected a PostgreSQL connection")) };
        let text = |cell: &Option<Vec<u8>>| cell.as_ref().map(|v| String::from_utf8_lossy(v).into_owned()).unwrap_or_default();
        let mut applied = 0;
        loop {
            session.simple("BEGIN")?;
            let step = (|session: &mut Session| -> Result<bool> {
                session.simple(&format!("SELECT pg_advisory_xact_lock({POSTGRES_LOCK})"))?;
                super::postgres_data::execute(session, POSTGRES_TABLE, &[], true)?;
                let rows = session.run("SELECT number::text, name, checksum FROM fortis_migrations ORDER BY number", &[], &[], false)?.rows;
                if rows.len() > files.len() || rows.iter().zip(files).any(|(r, f)| text(&r[0]) != f.number.to_string() || text(&r[1]) != f.name || text(&r[2]) != f.checksum) {
                    return Err(mismatch());
                }
                let Some(file) = files.get(rows.len()) else { return Ok(false) };
                let statements = super::postgres_split::split(file.number, &file.sql).map_err(unavailable)?;
                for statement in statements {
                    session.run(&statement, &[], &[], false)?;
                    if !session.in_transaction() {
                        return Err(unavailable(format!("migration {:04}: ended the transaction", file.number)));
                    }
                }
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| unavailable("migration clock unavailable"))?.as_secs() as i64;
                session.run("INSERT INTO fortis_migrations VALUES($1, $2, $3, $4)", &[20, 25, 25, 20],
                    &[Some(file.number.to_string()), Some(file.name.clone()), Some(file.checksum.clone()), Some(now.to_string())], false)?;
                Ok(true)
            })(session);
            let outcome = step.and_then(|more| super::postgres_data::commit(session).map(|()| more));
            match outcome {
                Ok(false) => return Ok(applied),
                Ok(true) => applied += 1,
                Err(mut e) => {
                    if session.open_transaction() { let _ = super::postgres_data::rollback(session); }
                    if !matches!(e.kind, ErrorKind::Busy | ErrorKind::MigrationMismatch) { e.kind = ErrorKind::Unavailable; }
                    return Err(e);
                }
            }
        }
    }
}

/// D-1785: the migration directory and its files are reached through no link, on the walk FileSystem uses.
#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::test_capabilities::Folder;

    fn applied(database: &Database, table: &str) -> bool {
        let db = database.connect().unwrap();
        !db.query(&format!("SELECT name FROM sqlite_master WHERE name='{table}'"), &[]).unwrap().is_empty()
    }

    /// A link at the migration directory, or a migration that is a link, is refused; nothing outside is read.
    #[test]
    fn a_link_in_the_migration_path_is_refused() {
        let (root, outside) = (Folder::new().unwrap(), Folder::new().unwrap());
        std::fs::write(outside.path().join("0001_evil.sql"), "CREATE TABLE evil(x)").unwrap();
        let migrations = root.path().join("migrations");
        std::os::unix::fs::symlink(outside.path(), &migrations).unwrap();
        let database = Database::open(root.path().join("db")).unwrap();
        assert_eq!(database.migrate(&migrations).unwrap_err().kind, ErrorKind::Unavailable);
        std::fs::remove_file(&migrations).unwrap();
        std::fs::create_dir(&migrations).unwrap();
        std::os::unix::fs::symlink(outside.path().join("0001_evil.sql"), migrations.join("0001_evil.sql")).unwrap();
        assert_eq!(database.migrate(&migrations).unwrap_err().kind, ErrorKind::Unavailable);
        std::fs::remove_file(migrations.join("0001_evil.sql")).unwrap();
        std::fs::create_dir(migrations.join("0001_dir.sql")).unwrap();
        assert_eq!(database.migrate(&migrations).unwrap_err().kind, ErrorKind::Unavailable, "a directory is no migration");
        assert!(!applied(&database, "evil"));
    }

    /// The reproduction of D-1785 under a real race: another thread swaps the migration directory for a link to a
    /// directory outside, holding a migration of the same name, and back, while migrations run on fresh databases.
    /// Before the fix (a listing and reads by path after a canonicalize check) some runs applied the outside one.
    #[test]
    fn racing_links_never_apply_an_outside_migration() {
        let (root, outside) = (Folder::new().unwrap(), Folder::new().unwrap());
        let migrations = root.path().join("migrations");
        std::fs::create_dir(&migrations).unwrap();
        std::fs::write(migrations.join("0001_tables.sql"), "CREATE TABLE good(x)").unwrap();
        std::fs::write(outside.path().join("0001_tables.sql"), "CREATE TABLE evil(x)").unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let racer = {
            let (m, o, stop) = (migrations.clone(), outside.path().to_path_buf(), stop.clone());
            std::thread::spawn(move || {
                let real = m.with_extension("real");
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    if std::fs::rename(&m, &real).is_ok() {
                        let _ = std::os::unix::fs::symlink(&o, &m);
                        let _ = std::fs::remove_file(&m);
                        let _ = std::fs::rename(&real, &m);
                    }
                }
            })
        };
        let mut evil = 0;
        for i in 0..1500 {
            let database = Database::open(root.path().join(format!("db{i}"))).unwrap();
            let _ = database.migrate(&migrations);
            if applied(&database, "evil") { evil += 1; }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        racer.join().unwrap();
        assert_eq!(evil, 0, "an outside migration was applied");
    }
}
