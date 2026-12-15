//! The fixed session store, sharing the model connection's hardening.
use super::*;
pub const TABLE: &str = "CREATE TABLE IF NOT EXISTS fortis_sessions(id TEXT PRIMARY KEY NOT NULL, caller TEXT NOT NULL, csrf TEXT NOT NULL, expiry INTEGER NOT NULL) STRICT";
/// The same table on PostgreSQL (X-1407), compared like a model's table.
pub const POSTGRES_TABLE: &str = "CREATE TABLE IF NOT EXISTS fortis_sessions(id text PRIMARY KEY, caller text NOT NULL, csrf text NOT NULL, expiry bigint NOT NULL)";

impl Db {
    /// `Sessions.createTable(db)`: the session table for this connection's engine.
    pub fn create_sessions(&self) -> Result<()> {
        self.execute_for(TABLE, POSTGRES_TABLE, &[]).map(|_| ())
    }
}

#[cfg(feature = "postgres")]
mod postgres_store {
    use super::super::postgres::Session;
    use super::*;
    fn text(cell: &Option<Vec<u8>>) -> String {
        cell.as_ref().map(|v| String::from_utf8_lossy(v).into_owned()).unwrap_or_default()
    }
    pub fn load(s: &mut Session, id: &str, now: i64) -> Result<Option<(String, String)>> {
        let rows = s.run("SELECT caller, csrf, expiry::text FROM fortis_sessions WHERE id = $1", &[25], &[Some(id.into())], false)?.rows;
        let Some(row) = rows.first() else { return Ok(None) };
        let expiry: i64 = text(&row[2]).parse().map_err(|_| unavailable("invalid session expiry"))?;
        if expiry <= now {
            s.run("DELETE FROM fortis_sessions WHERE id = $1", &[25], &[Some(id.into())], false)?;
            return Ok(None);
        }
        Ok(Some((text(&row[0]), text(&row[1]))))
    }
    pub fn start(s: &mut Session, old: Option<&str>, id: &str, caller: &str, csrf: &str, expiry: i64, now: i64) -> Result<()> {
        s.simple("BEGIN")?;
        let r = (|| -> Result<()> {
            s.run("DELETE FROM fortis_sessions WHERE expiry <= $1", &[20], &[Some(now.to_string())], false)?;
            if let Some(old) = old { s.run("DELETE FROM fortis_sessions WHERE id = $1", &[25], &[Some(old.into())], false)?; }
            s.run("INSERT INTO fortis_sessions VALUES($1, $2, $3, $4)", &[25, 25, 25, 20],
                &[Some(id.into()), Some(caller.into()), Some(csrf.into()), Some(expiry.to_string())], false)?;
            super::super::postgres_data::commit(s)
        })();
        if r.is_err() && s.open_transaction() { let _ = super::super::postgres_data::rollback(s); }
        r
    }
    pub fn end(s: &mut Session, id: &str) -> Result<()> {
        s.run("DELETE FROM fortis_sessions WHERE id = $1", &[25], &[Some(id.into())], false).map(|_| ())
    }
}

impl Database {
    pub fn session_load(&self, id: &str, now: i64) -> Result<Option<(String, String)>> {
        let db = self.connect()?;
        #[cfg(feature = "postgres")]
        if let Link::Postgres(s) = &mut db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?.conn { return postgres_store::load(s, id, now) }
        let mut state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        let conn = state.sqlite()?;
        let row: Option<(String, String, i64)> = conn.query_row("SELECT caller,csrf,expiry FROM fortis_sessions WHERE id=?1", [id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        match row {
            Some((_, _, expiry)) if expiry <= now => { conn.execute("DELETE FROM fortis_sessions WHERE id=?1", [id])?; Ok(None) }
            Some((caller, csrf, _)) => Ok(Some((caller, csrf))),
            None => Ok(None),
        }
    }
    pub fn session_start(&self, old: Option<&str>, id: &str, caller: &str, csrf: &str, expiry: i64, now: i64) -> Result<()> {
        let db = self.connect()?;
        #[cfg(feature = "postgres")]
        if let Link::Postgres(s) = &mut db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?.conn { return postgres_store::start(s, old, id, caller, csrf, expiry, now) }
        let mut state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        let tx = state.sqlite()?.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM fortis_sessions WHERE expiry<=?1", [now])?;
        if let Some(old) = old { tx.execute("DELETE FROM fortis_sessions WHERE id=?1", [old])?; }
        tx.execute("INSERT INTO fortis_sessions VALUES(?1,?2,?3,?4)", rusqlite::params![id,caller,csrf,expiry])?;
        tx.commit()?;
        Ok(())
    }
    pub fn session_end(&self, id: &str) -> Result<()> {
        let db = self.connect()?;
        #[cfg(feature = "postgres")]
        if let Link::Postgres(s) = &mut db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?.conn { return postgres_store::end(s, id) }
        let mut state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        state.sqlite()?.execute("DELETE FROM fortis_sessions WHERE id=?1", [id])?;
        Ok(())
    }
}
