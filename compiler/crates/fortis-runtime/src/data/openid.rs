//! The fixed store of sign-ins in progress (`fortis.security.openid`; Platform 8.4; X-1418), sharing the model
//! connection's hardening as the session store does. A row is keyed by its state's hash; the state, the binding value
//! and the session identifier are stored only as hashes.
use super::*;

pub const TABLE: &str = "CREATE TABLE IF NOT EXISTS fortis_openid_flows(state_hash TEXT PRIMARY KEY NOT NULL, binding_hash TEXT NOT NULL, \
nonce TEXT NOT NULL, verifier TEXT NOT NULL, issuer TEXT NOT NULL, client_id TEXT NOT NULL, \
redirect_uri TEXT NOT NULL, next TEXT, session_hash TEXT, expires INTEGER NOT NULL) STRICT";

/// The flows stay in a SQLite database (D-3035): on a PostgreSQL one (X-1407) the table, `begin` and `complete` fail
/// `data.unavailable` with this detail, on every backend (interpreter/openid.py's `SQLITE_ONLY`).
pub const SQLITE_ONLY: &str = "sign-in keeps its flows in a SQLite database";

impl Db {
    /// `OpenIdProvider.createTable(db)`: the table of sign-ins in progress, on a SQLite database (D-3035).
    pub fn create_openid_flows(&self) -> Result<()> {
        if self.1 == Engine::Postgres {
            return Err(unavailable(SQLITE_ONLY));
        }
        self.execute(TABLE, &[]).map(|_| ())
    }
}

/// One sign-in in progress, as `begin` records it.
#[derive(Clone, Debug, PartialEq)]
pub struct Flow {
    pub state_hash: String,
    pub binding_hash: String,
    pub nonce: String,
    pub verifier: String,
    pub issuer: String,
    pub client_id: String,
    pub redirect_uri: String,
    pub next: Option<String>,
    pub session_hash: Option<String>,
    pub expires: i64,
}

impl Database {
    /// Records `flow` in one write transaction that also deletes the expired ones.
    pub fn openid_begin(&self, flow: &Flow, now: i64) -> Result<()> {
        let db = self.connect()?;
        let mut state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        let tx = state.sqlite().map_err(|_| unavailable(SQLITE_ONLY))?.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM fortis_openid_flows WHERE expires<=?1", [now])?;
        tx.execute("INSERT INTO fortis_openid_flows VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)", rusqlite::params![
            flow.state_hash, flow.binding_hash, flow.nonce, flow.verifier, flow.issuer, flow.client_id, flow.redirect_uri, flow.next, flow.session_hash, flow.expires,
        ])?;
        tx.commit()?;
        Ok(())
    }

    /// The sign-in a state's hash names, taken: read and deleted in one write transaction, so it is used once.
    pub fn openid_take(&self, state_hash: &str) -> Result<Option<Flow>> {
        let db = self.connect()?;
        let mut state = db.0.lock().map_err(|_| unavailable("database connection lock poisoned"))?;
        let tx = state.sqlite().map_err(|_| unavailable(SQLITE_ONLY))?.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let row = tx.query_row(
            "SELECT binding_hash,nonce,verifier,issuer,client_id,redirect_uri,next,session_hash,expires FROM fortis_openid_flows WHERE state_hash=?1",
            [state_hash],
            |r| Ok(Flow { state_hash: state_hash.to_string(), binding_hash: r.get(0)?, nonce: r.get(1)?, verifier: r.get(2)?, issuer: r.get(3)?, client_id: r.get(4)?,
                redirect_uri: r.get(5)?, next: r.get(6)?, session_hash: r.get(7)?, expires: r.get(8)? }),
        ).optional()?;
        tx.execute("DELETE FROM fortis_openid_flows WHERE state_hash=?1", [state_hash])?;
        tx.commit()?;
        Ok(row)
    }
}
