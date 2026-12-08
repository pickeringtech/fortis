//! The fixed session store, sharing the model connection's hardening.
use super::*;
pub const TABLE: &str = "CREATE TABLE IF NOT EXISTS fortis_sessions(id TEXT PRIMARY KEY NOT NULL, caller TEXT NOT NULL, csrf TEXT NOT NULL, expiry INTEGER NOT NULL) STRICT";
impl Database {
    pub fn session_load(&self, id: &str, now: i64) -> Result<Option<(String, String)>> {
        let db = self.connect()?;
        let state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        let row: Option<(String, String, i64)> = state.conn.query_row("SELECT caller,csrf,expiry FROM fortis_sessions WHERE id=?1", [id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        match row {
            Some((_, _, expiry)) if expiry <= now => { state.conn.execute("DELETE FROM fortis_sessions WHERE id=?1", [id])?; Ok(None) }
            Some((caller, csrf, _)) => Ok(Some((caller, csrf))),
            None => Ok(None),
        }
    }
    pub fn session_start(&self, old: Option<&str>, id: &str, caller: &str, csrf: &str, expiry: i64, now: i64) -> Result<()> {
        let db = self.connect()?;
        let mut state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        let tx = state.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM fortis_sessions WHERE expiry<=?1", [now])?;
        if let Some(old) = old { tx.execute("DELETE FROM fortis_sessions WHERE id=?1", [old])?; }
        tx.execute("INSERT INTO fortis_sessions VALUES(?1,?2,?3,?4)", rusqlite::params![id,caller,csrf,expiry])?;
        tx.commit()?;
        Ok(())
    }
    pub fn session_end(&self, id: &str) -> Result<()> {
        let db = self.connect()?;
        let state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        state.conn.execute("DELETE FROM fortis_sessions WHERE id=?1", [id])?;
        Ok(())
    }
}
