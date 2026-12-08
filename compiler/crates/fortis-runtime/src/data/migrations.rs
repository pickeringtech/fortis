//! Numbered immutable migrations, each committed with its ledger entry (X-1011).
use super::*;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

const TABLE: &str = "CREATE TABLE IF NOT EXISTS fortis_migrations(number INTEGER PRIMARY KEY, name TEXT NOT NULL, checksum TEXT NOT NULL, applied_at INTEGER NOT NULL) STRICT";
struct File { number: i64, name: String, checksum: String, sql: String }
fn mismatch() -> DataError {
    DataError { kind: ErrorKind::MigrationMismatch, detail: String::new(), column: String::new() }
}
/// The directory is reached through no link and held, listed through the held handle, and each file opened below it
/// as FileSystem's reads open one, a regular file only, so a link another process swaps into the path after the
/// FileSystem check cannot make it read migrations from outside the root (D-1785).
fn files(directory: &Path) -> Result<Vec<File>> {
    use crate::test_capabilities::{self as confine, Refusal};
    let refused = |r: Refusal| unavailable(if r == Refusal::Unsupported { confine::UNSUPPORTED } else { "migration file unavailable" });
    let held = confine::open_dir(directory).map_err(refused)?;
    let mut files = Vec::new();
    for entry in held.names().map_err(refused)? {
        let name = entry.to_string_lossy().into_owned();
        if !name.ends_with(".sql") { continue; }
        let bytes = name.as_bytes();
        if bytes.len() < 10 || !bytes[..4].iter().all(u8::is_ascii_digit) || bytes[4] != b'_'
            || !bytes[5..bytes.len()-4].iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_') { return Err(mismatch()); }
        let mut raw = Vec::new();
        std::io::Read::read_to_end(&mut held.read(&entry).map_err(refused)?, &mut raw).map_err(|_| unavailable("migration file unavailable"))?;
        let checksum = crate::telemetry::sha256(&raw).iter().map(|b| format!("{b:02x}")).collect();
        files.push(File { number: name[..4].parse().map_err(|_| mismatch())?, name, checksum,
            sql: String::from_utf8(raw).map_err(|_| unavailable("migration file unavailable"))? });
    }
    files.sort_by_key(|f| f.number);
    if files.iter().enumerate().any(|(i, f)| f.number != i as i64 + 1) { return Err(mismatch()); }
    Ok(files)
}
fn authorizer(ctx: AuthContext<'_>) -> Authorization {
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
    if table.is_some_and(|s| s.eq_ignore_ascii_case("fortis_migrations")) { Authorization::Deny } else { Authorization::Allow }
}
impl Database {
    /// The backend has authorised this absolute directory with FileSystem.
    pub fn migrate(&self, directory: &Path) -> Result<usize> {
        let _operation = Operation::new("MIGRATE", "");
        let files = files(directory)?;
        let db = self.connect()?;
        let mut state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        let conn = &mut state.conn;
        let mut applied = 0;
        loop {
            conn.execute_batch("BEGIN IMMEDIATE")?;
            let step = (|| -> Result<bool> {
                create_table(conn, TABLE)?;
                let rows: Vec<(i64, String, String)> = conn.prepare("SELECT number,name,checksum FROM fortis_migrations ORDER BY number")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
                if rows.len() > files.len() || rows.iter().zip(&files).any(|(r,f)| r.0 != f.number || r.1 != f.name || r.2 != f.checksum) { return Err(mismatch()); }
                let Some(file) = files.get(rows.len()) else { return Ok(false); };
                conn.authorizer(Some(authorizer))?;
                let result = conn.execute_batch(&file.sql);
                let cleared = conn.authorizer(None::<fn(AuthContext<'_>) -> Authorization>);
                result?; cleared?;
                // SQLite authorises trigger bodies only when a firing statement is prepared.
                let protected: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM (SELECT type,sql FROM sqlite_master UNION ALL SELECT type,sql FROM sqlite_temp_master) WHERE type IN ('trigger','view') AND (instr(lower(sql),'fortis_migrations') > 0 OR instr(lower(sql),'fortis_sessions') > 0))", [], |r| r.get(0))?;
                if protected { return Err(unavailable("migration schema names a kit table")); }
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
