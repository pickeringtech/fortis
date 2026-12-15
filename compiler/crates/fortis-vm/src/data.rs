//! The VM's data-kit value boundary. Engine errors are declared kit failures.
use crate::{intrinsics::{failure, fs_resolve}, machine::{Vm, R}, value::{shared, Value}};
use crate::sync::Rc;
use fortis_runtime::data::{self as host, DataError, ErrorKind};

pub fn error(e: DataError) -> Value {
    match e.kind {
        ErrorKind::MigrationMismatch => return failure("data.migration_mismatch", vec![]),
        // a database host the `Network` does not reach, as its HTTP client names it (X-1359, X-1407)
        ErrorKind::NotAllowed => return failure(fortis_runtime::egress::NOT_ALLOWED, vec![("host", Value::str(&e.detail))]),
        ErrorKind::Unreachable => return failure("network.unreachable", vec![("host", Value::str(&e.detail))]),
        _ => {}
    }
    let code = match e.kind { ErrorKind::Busy => "data.busy", ErrorKind::Conflict => "data.conflict", ErrorKind::BadRow => "data.bad_row", _ => "data.unavailable" };
    let mut payload = vec![("message", Value::str(&e.detail))];
    if e.kind == ErrorKind::BadRow { payload.push(("column", Value::str(&e.column))); }
    let f = failure(code, payload);
    if let Value::Failure(f) = &f { f.borrow_mut().message = Rc::from(if e.kind == ErrorKind::BadRow { "${column}: ${message}" } else { "${message}" }); }
    f
}
fn unavailable(message: &str) -> Value { error(DataError { kind: ErrorKind::Unavailable, detail: message.into(), column: String::new() }) }
fn result<T>(r: Result<T, DataError>, value: impl FnOnce(T) -> Value) -> Value { r.map_or_else(error, value) }

pub fn call(vm: &mut Vm, name: &str, a: &[Value]) -> R<Value> {
    let a: Vec<_> = a.iter().map(Value::deref).collect();
    let value = match (name, a.as_slice()) {
        ("Sqlite.open" | "kit:fortis.data.sqlite:Sqlite", [Value::Cap(files), Value::Str(path)]) => {
            if path.is_empty() || &**path == ":memory:" || path.contains('\0') {
                failure("path.invalid", vec![("text", Value::str(path))])
            } else {
                match fs_resolve(files, path) {
                    Ok(full) => {
                        let _outside = crate::http::outside(vm);
                        result(host::Database::open(full), Value::Database)
                    }
                    Err(e) => e,
                }
            }
        }
        // `Postgres.open(network, url:, poolSize:, certificates:)` (X-1407): the URL a secret, read here and never
        // shown; the `Network`'s `allowHosts` list and a test's loopback limit apply before anything is looked up
        ("Postgres.open", [network @ Value::Cap(c), Value::Secret(url), Value::Int(size), certificates]) => {
            #[cfg(feature = "postgres")]
            {
                let url = crate::intrinsics::text(url)?;
                let certificates = match certificates { Value::Null => None, other => Some(crate::intrinsics::text(other)?.to_string()) };
                let hosts = crate::intrinsics::network_hosts(network)?;
                let loopback = matches!(c.state.borrow().get("loopback"), Some(Value::Bool(true)));
                let size = usize::try_from(*size).unwrap_or(0);
                let _outside = crate::http::outside(vm);
                result(host::Database::postgres(&url, size, certificates.as_deref(), hosts.as_ref(), loopback), Value::Database)
            }
            #[cfg(not(feature = "postgres"))]
            {
                let _ = (network, c, url, size, certificates);
                unavailable("PostgreSQL unavailable: this VM was built without the postgres feature")
            }
        }
        ("Database.migrate", [Value::Database(db), Value::Cap(files), Value::Str(path)]) => {
            match fs_resolve(files, path) {
                Ok(full) => { let _outside = crate::http::outside(vm); result(db.migrate(std::path::Path::new(&full)), |n| Value::Int(n as i128)) }
                Err(e) => e,
            }
        }
        ("Database.connect", [Value::Database(db)]) => {
            let _outside = crate::http::outside(vm);
            result(db.connect(), |db| Value::Db(Rc::new(db)))
        }
        ("Database.reachable", [Value::Database(db)]) => {
            let _outside = crate::http::outside(vm);
            Value::Bool(db.reachable())
        }
        ("Db.transaction", [Value::Db(db)]) => {
            let _outside = crate::http::outside(vm);
            result(db.begin(), |tx| Value::Tx(shared(tx)))
        }
        ("Tx.commit" | "Tx.rollback" | "Tx.abandon", [Value::Tx(tx)]) => {
            let (v, errors) = {
                let _outside = crate::http::outside(vm);
                let mut tx = tx.borrow_mut();
                let v = if name == "Tx.commit" { result(tx.commit(), |_| Value::Void) }
                    else { tx.abandon(); Value::Void };
                (v, tx.take_cleanup_errors())
            };
            for e in errors { vm.emit_report(&error(e), "cleanup"); }
            v
        }
        // the private intrinsics with one statement per engine (X-1407): the connection's engine chooses
        ("fortis.data.execute" | "fortis.data.query", [conn, Value::Str(sqlite), Value::Str(postgres), Value::List(params)]) => {
            let params: Option<Vec<String>> = params.borrow().iter().map(|p| match p.deref() { Value::Str(s) => Some(s.to_string()), _ => None }).collect();
            let Some(params) = params else { return Ok(unavailable("parameters must be canonical text")) };
            let _outside = crate::http::outside(vm);
            if name.ends_with(".execute") {
                let r = match conn { Value::Db(db) => db.execute_for(sqlite, postgres, &params), Value::Tx(tx) => tx.borrow().execute_for(sqlite, postgres, &params), _ => return Ok(unavailable("connection has no database adapter")) };
                result(r, |n| Value::Int(n as i128))
            } else {
                let r = match conn { Value::Db(db) => db.query_for(sqlite, postgres, &params), Value::Tx(tx) => tx.borrow().query_for(sqlite, postgres, &params), _ => return Ok(unavailable("connection has no database adapter")) };
                result(r, |rows| Value::List(shared(rows.iter().map(|s| Value::str(s)).collect())))
            }
        }
        ("fortis.data.execute" | "fortis.data.query", [conn, Value::Str(sql), Value::List(params)]) => {
            let params: Option<Vec<String>> = params.borrow().iter().map(|p| match p.deref() { Value::Str(s) => Some(s.to_string()), _ => None }).collect();
            let Some(params) = params else { return Ok(unavailable("parameters must be canonical text")) };
            let _outside = crate::http::outside(vm);
            if name.ends_with(".execute") {
                let r = match conn { Value::Db(db) => db.execute(sql, &params), Value::Tx(tx) => tx.borrow().execute(sql, &params), _ => return Ok(unavailable("connection has no database adapter")) };
                result(r, |n| Value::Int(n as i128))
            } else {
                let r = match conn { Value::Db(db) => db.query(sql, &params), Value::Tx(tx) => tx.borrow().query(sql, &params), _ => return Ok(unavailable("connection has no database adapter")) };
                result(r, |rows| Value::List(shared(rows.iter().map(|s| Value::str(s)).collect())))
            }
        }
        _ => unavailable("invalid data intrinsic arguments"),
    };
    Ok(value)
}
