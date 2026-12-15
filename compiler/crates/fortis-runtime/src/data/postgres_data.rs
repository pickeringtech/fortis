//! The data kit's statements on PostgreSQL (X-1407): the same header, hints, parameters and row format as SQLite's
//! (`super::statement`), run by the wire client (`postgres`), with transaction control and `createTable`'s comparison.
use super::postgres::{self, cell_text, hint_oid, param_text, Session, ABORTED, UNAVAILABLE};
use super::{bad, busy, is_create, quote, statement, unavailable, Result};

/// The first words of a statement the private intrinsics never run on PostgreSQL, beside SQLite's list in
/// `statement`: transaction control is an intrinsic.
fn refuse(sql: &str) -> Result<()> {
    let first = sql.split_whitespace().next().unwrap_or("").to_ascii_uppercase();
    if matches!(first.as_str(), "START" | "ABORT" | "PREPARE") {
        return Err(unavailable("transaction control is an intrinsic, not a statement"));
    }
    Ok(())
}

/// A block's statement runs on its own engine alone (LR 16.3): a `sqlite` block's statement on a PostgreSQL connection
/// is refused loudly, as a PostgreSQL one is on SQLite (`super::prepare`); a model's names no dialect.
fn own_dialect(dialect: Option<&str>) -> Result<()> {
    if dialect.is_some_and(|d| d != "postgres") {
        return Err(unavailable("statement for SQLite on a PostgreSQL database"));
    }
    Ok(())
}

fn values(params: &[String], hints: &[String]) -> Result<(Vec<u32>, Vec<Option<String>>)> {
    if !hints.is_empty() && params.len() != hints.len() {
        return Err(unavailable("parameter type hint count differs"));
    }
    let texts = params.iter().enumerate().map(|(i, p)| param_text(p, hints.get(i).map_or("", String::as_str))).collect::<Result<Vec<_>>>()?;
    Ok((hints.iter().map(|h| hint_oid(h)).collect(), texts))
}

pub fn execute(session: &mut Session, text: &str, params: &[String], tx: bool) -> Result<usize> {
    let s = statement(text)?;
    own_dialect(s.dialect.as_deref())?;
    refuse(s.sql)?;
    let (oids, values) = values(params, &s.params)?;
    if is_create(s.sql) {
        if !values.is_empty() {
            return Err(unavailable("createTable takes no parameters"));
        }
        return create_table(session, s.sql, tx);
    }
    let answer = session.run(s.sql, &oids, &values, tx)?;
    if answer.columns.as_ref().is_some_and(|c| !c.is_empty()) {
        return Err(unavailable("execute statement returns rows"));
    }
    Ok(answer.affected as usize)
}

pub fn query(session: &mut Session, text: &str, params: &[String], tx: bool) -> Result<Vec<String>> {
    let s = statement(text)?;
    own_dialect(s.dialect.as_deref())?;
    refuse(s.sql)?;
    let (oids, values) = values(params, &s.params)?;
    let answer = session.run(s.sql, &oids, &values, tx)?;
    let columns = answer.columns.filter(|c| !c.is_empty()).ok_or_else(|| unavailable("query statement returns no columns"))?;
    if columns.iter().map(|(n, _)| n).collect::<std::collections::BTreeSet<_>>().len() != columns.len() {
        return Err(unavailable("duplicate result column"));
    }
    if !s.columns.is_empty() && s.columns.len() != columns.len() {
        return Err(unavailable("column type hint count differs"));
    }
    let mut out = Vec::with_capacity(answer.rows.len());
    for row in &answer.rows {
        let mut fields = Vec::with_capacity(columns.len());
        for (i, (name, oid)) in columns.iter().enumerate() {
            let cell = cell_text(row[i].as_deref(), *oid, s.columns.get(i).map_or("", String::as_str), name)?;
            fields.push(format!("{}:{cell}", quote(name)));
        }
        out.push(format!("{{{}}}", fields.join(",")));
    }
    Ok(out)
}

/// Every PostgreSQL transaction is serialisable, so read-check-write inside a `Tx` cannot lose an update, as it
/// cannot under SQLite's one writer; a conflicting transaction fails `Busy` (the owner's decision of 9 December, P-Q2).
pub fn begin(session: &mut Session) -> Result<()> {
    session.simple("BEGIN ISOLATION LEVEL SERIALIZABLE")?;
    if !session.in_transaction() { return Err(unavailable(UNAVAILABLE)) }
    Ok(())
}

/// PostgreSQL answers COMMIT of a transaction it had already failed with the tag ROLLBACK.
pub fn commit(session: &mut Session) -> Result<()> {
    let answer = session.simple("COMMIT")?;
    if answer.tag != "COMMIT" { return Err(unavailable(ABORTED)) }
    Ok(())
}

/// Cleanup's rollback has five seconds, as SQLite's busy timeout gives it; after that the connection closes, and the
/// server rolls the transaction back itself.
pub fn rollback(session: &mut Session) -> Result<()> {
    session.simple_within("ROLLBACK", super::BUSY_TIMEOUT).map(|_| ())
}

/// The table a `CREATE TABLE` statement names, as PostgreSQL would read it: a quoted name unquoted, a bare one in
/// lower case.
fn table_name(sql: &str) -> Result<(String, usize)> {
    let invalid = || unavailable("invalid CREATE");
    let upper = sql.to_ascii_uppercase();
    let mut at = upper.find("TABLE").ok_or_else(invalid)? + 5;
    let rest = upper[at..].trim_start();
    at = sql.len() - rest.len();
    if rest.starts_with("IF NOT EXISTS") {
        at += "IF NOT EXISTS".len();
        at += sql[at..].len() - sql[at..].trim_start().len();
    }
    let s = &sql[at..];
    if let Some(quoted) = s.strip_prefix('"') {
        let mut name = String::new();
        let mut chars = quoted.char_indices();
        while let Some((i, c)) = chars.next() {
            if c == '"' {
                if quoted[i + 1..].starts_with('"') { name.push('"'); chars.next(); continue }
                return Ok((name, at + i + 2));
            }
            name.push(c);
        }
        Err(invalid())
    } else {
        let end = s.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).unwrap_or(s.len());
        if end == 0 { return Err(invalid()) }
        Ok((s[..end].to_ascii_lowercase(), at + end))
    }
}

/// How PostgreSQL describes a table: each column's name, type, nullability, default, identity, generation and
/// collation in order, and its constraints' kinds and definitions in a fixed order.
const DESCRIBE_COLUMNS: &str = "SELECT a.attname AS name, format_type(a.atttypid, a.atttypmod) AS type, a.attnotnull AS notnull, \
    pg_get_expr(d.adbin, d.adrelid) AS default, a.attidentity::text AS identity, a.attgenerated::text AS generated, \
    co.collname::text AS collation FROM pg_attribute a LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
    LEFT JOIN pg_collation co ON co.oid = a.attcollation AND a.attcollation <> 0 \
    WHERE a.attrelid = $1::oid AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum";
const DESCRIBE_CONSTRAINTS: &str = "SELECT c.contype::text AS kind, pg_get_constraintdef(c.oid) AS definition FROM pg_constraint c \
    WHERE c.conrelid = $1::oid AND c.contype <> 'n' ORDER BY 1, 2";

fn describe(session: &mut Session, oid: &str) -> Result<(Vec<Vec<Option<Vec<u8>>>>, Vec<Vec<Option<Vec<u8>>>>)> {
    let columns = session.run(DESCRIBE_COLUMNS, &[25], &[Some(oid.into())], true)?.rows;
    let constraints = session.run(DESCRIBE_CONSTRAINTS, &[25], &[Some(oid.into())], true)?.rows;
    Ok((columns, constraints))
}

fn relation(session: &mut Session, name: &str) -> Result<Option<String>> {
    let rows = session.run("SELECT to_regclass($1)::oid::text AS oid", &[25], &[Some(name.into())], true)?.rows;
    Ok(rows.into_iter().next().and_then(|r| r.into_iter().next().flatten()).map(|v| String::from_utf8_lossy(&v).into_owned()))
}

/// How PostgreSQL reports that another connection made the same table while this `CREATE TABLE IF NOT EXISTS` ran,
/// where SQLite would have serialised the two: the relation exists (`42P07`), a catalogue key of the table's is taken
/// (`23505`, on the name of its row type, itself or its sequence, once the other has committed), or its row type
/// exists (`42710`, when the other commits between this statement's look for the relation and its making of the type;
/// D-3171). Each means the other's table is committed, so the statement, run once more, finds it and goes on to the
/// comparison. A refusal with another cause (a type of the name that is no table's, say) fails again, and that
/// failure is the answer.
const CONCURRENT_CREATE: [&str; 3] = ["42P07", "23505", "42710"];

/// `Model.createTable` (Platform 5.2, 5.4; X-966): `CREATE TABLE IF NOT EXISTS`, then the existing table compared
/// with the model's by asking PostgreSQL to describe both: inside a transaction (or a savepoint of the caller's) that
/// rolls back, the expected table is made as a temporary table from the same statement, and the two are compared
/// column by column and by their constraints, so PostgreSQL's own rewriting of expressions cannot make equal tables
/// differ (P-D12). A difference is `BadRow` naming the column, as on SQLite. It never alters a table.
fn create_table(session: &mut Session, sql: &str, tx: bool) -> Result<usize> {
    let (table, after) = table_name(sql)?;
    let create = if sql[..after].to_ascii_uppercase().contains("IF NOT EXISTS") { sql.to_string() } else {
        let at = sql.to_ascii_uppercase().find("TABLE").ok_or_else(|| unavailable("invalid CREATE"))? + 5;
        format!("CREATE TABLE IF NOT EXISTS{}", &sql[at..])
    };
    if let Err((e, code)) = session.run_coded(&create, &[], &[], tx) {
        if !code.as_deref().is_some_and(|c| CONCURRENT_CREATE.contains(&c)) { return Err(e) }
        session.run(&create, &[], &[], tx)?;
    }
    let quoted = format!("\"{}\"", table.replace('"', "\"\""));
    let temporary = format!("CREATE TEMPORARY TABLE {quoted}{}", &sql[after..]);
    let opened = if tx { session.simple("SAVEPOINT fortis_compare")?; false } else { session.simple("BEGIN")?; true };
    let compared = (|| -> Result<()> {
        let real = relation(session, &quoted)?.ok_or_else(|| unavailable(format!("{table}: expected a table")))?;
        session.run(&temporary, &[], &[], true)?;
        let expected = relation(session, &format!("pg_temp.{quoted}"))?.ok_or_else(|| unavailable(UNAVAILABLE))?;
        let (want, want_constraints) = describe(session, &expected)?;
        let (got, got_constraints) = describe(session, &real)?;
        let name = |row: Option<&Vec<Option<Vec<u8>>>>| row.and_then(|r| r[0].as_ref()).map(|v| String::from_utf8_lossy(v).into_owned());
        for i in 0..want.len().max(got.len()) {
            if want.get(i) != got.get(i) {
                return Err(bad(&name(want.get(i)).or_else(|| name(got.get(i))).unwrap_or_else(|| table.clone()), "schema mismatch"));
            }
        }
        if want_constraints != got_constraints {
            return Err(bad("", "constraint mismatch"));
        }
        Ok(())
    })();
    let undone = if opened { session.simple("ROLLBACK") } else { session.simple("ROLLBACK TO SAVEPOINT fortis_compare; RELEASE SAVEPOINT fortis_compare") };
    compared?;
    undone?;
    if tx && !session.in_transaction() { return Err(busy(postgres::BUSY)) }
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sqlite_blocks_statement_is_refused_and_a_models_runs() {
        let block = statement(r#"/*fortis.data {"dialect":"sqlite","params":[],"columns":["Int"],"scalar":true}*/ SELECT 1"#).unwrap();
        assert_eq!(own_dialect(block.dialect.as_deref()).unwrap_err().detail, "statement for SQLite on a PostgreSQL database");
        let model = statement(r#"/*fortis.data {"params":["Int"],"columns":[]}*/ DELETE FROM items WHERE id = $1"#).unwrap();
        assert!(own_dialect(model.dialect.as_deref()).is_ok());
        let postgres = statement(r#"/*fortis.data {"dialect":"postgres","params":[],"columns":[]}*/ SELECT 1"#).unwrap();
        assert!(own_dialect(postgres.dialect.as_deref()).is_ok());
    }

    #[test]
    fn a_create_statement_names_its_table_as_postgresql_reads_it() {
        for (sql, name) in [(r#"CREATE TABLE IF NOT EXISTS "items" ("id" bigint)"#, "items"), (r#"CREATE TABLE "a""b" (x int)"#, "a\"b"),
                            ("CREATE TABLE Items (x int)", "items"), ("create table if not exists t_1(x int)", "t_1")] {
            assert_eq!(table_name(sql).unwrap().0, name, "{sql}");
        }
        assert!(table_name("CREATE TABLE (x int)").is_err());
    }
}
