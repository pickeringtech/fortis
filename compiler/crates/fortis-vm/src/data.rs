//! The VM's data-kit value boundary. Engine errors are declared kit failures.
use crate::{intrinsics::{failure, fs_resolve}, machine::{Vm, R}, value::{shared, Value}};
use crate::sync::Rc;
use fortis_runtime::data::{self as host, DataError, ErrorKind};

pub fn error(e: DataError) -> Value {
    if e.kind == ErrorKind::MigrationMismatch { return failure("data.migration_mismatch", vec![]); }
    let code = match e.kind { ErrorKind::Busy => "data.busy", ErrorKind::Conflict => "data.conflict", ErrorKind::BadRow => "data.bad_row", ErrorKind::Unavailable => "data.unavailable", ErrorKind::MigrationMismatch => "data.migration_mismatch" };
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
