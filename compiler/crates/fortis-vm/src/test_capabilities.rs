//! Test-only adapters. Live host output is deliberately not involved (X-817).
use crate::value::{Value, shared};
use crate::sync::{Rc, Cell};
use crate::machine::{R, dynamic};
use fortis_diag::Json;
use fortis_runtime::test_capabilities::Folder;

pub struct Supplied {
    pub args: Vec<(String, Value)>,
    kinds: Vec<String>,
    seed: u64,
    _folders: Vec<Folder>,
}
impl Supplied {
    pub fn new(params: &[(String, String)], seed: u64) -> std::io::Result<Self> {
        let mut out = Self { args: vec![], kinds: vec![], seed, _folders: vec![] };
        for (name, kind) in params {
            let Some(key) = crate::intrinsics::cap_kind(kind) else { return Err(std::io::Error::other("unsupported test capability")); };
            let value = crate::intrinsics::cap(key);
            let Value::Cap(c) = &value else { unreachable!() };
            {
                let mut state = c.state.borrow_mut();
                state.insert("test".into(), Value::Bool(true));
                match kind.as_str() {
                    "Clock" => { state.insert("frozen".into(), Value::Time(0)); },
                    "Random" => { state.insert("seed".into(), Value::Int(seed as i128)); },
                    "Console" => { state.insert("lines".into(), Value::List(shared(vec![]))); },
                    "Environment" => {},
                    // serves and connects on loopback only (LR 14; R13, X-932): the host binds 127.0.0.1 for it
                    "Network" => { state.insert("loopback".into(), Value::Bool(true)); },
                    "FileSystem" => {
                        if let Ok(folder) = Folder::new() {
                            state.insert("root".into(), Value::str(&folder.path().to_string_lossy()));
                            out._folders.push(folder);
                        }
                    },
                    _ => return Err(std::io::Error::other("unsupported test capability")),
                }
            }
            out.kinds.push(kind.clone());
            out.args.push((name.clone(), value));
        }
        Ok(out)
    }
    pub fn evidence(&self, record: &mut Json, status: &str) {
        if self.kinds.is_empty() { return; }
        if let Json::Obj(fields) = record {
            fields.insert("capabilities".into(), Json::strs(self.kinds.clone()));
            fields.insert("seed".into(), Json::str(self.seed.to_string()));
            if self.kinds.iter().any(|k| k == "Clock") { fields.insert("clock".into(), Json::str("0")); }
            if status != "pass" {
                for (_, v) in &self.args {
                    if let Value::Cap(c) = v {
                        if let Some(Value::List(lines)) = c.state.borrow().get("lines") {
                            fields.insert("printed".into(), Json::strs(lines.borrow().iter().map(|v| if let Value::Str(s) = v { s.to_string() } else { unreachable!() })));
                        }
                    }
                }
            }
        }
    }
}

pub fn call(name: &str, args: &[Value]) -> Option<R<Value>> {
    let Value::Cap(c) = args.first()?.deref() else { return None; };
    if !matches!(c.state.borrow().get("test"), Some(Value::Bool(true))) { return None; }
    Some(match name {
        "Console.print" => {
            let Some(Value::Str(line)) = args.get(1).map(Value::deref) else { return Some(dynamic("Console.print needs text")); };
            let state = c.state.borrow();
            let Some(Value::List(lines)) = state.get("lines") else { return Some(dynamic("test console has no lines")); };
            lines.borrow_mut().push(Value::Str(line));
            Ok(Value::Void)
        },
        "Console.printed" => {
            let state = c.state.borrow();
            let Some(Value::List(lines)) = state.get("lines") else { return Some(dynamic("test console has no lines")); };
            let copy = lines.borrow().clone();
            Ok(Value::List(shared(copy)))
        },
        // a variable the test command passed with `--env` (LR 14; P-Q4, X-1407), else absence (X-817)
        "Environment.get" => Ok(match args.get(1).map(Value::deref) {
            Some(Value::Str(name)) => fortis_runtime::test_capabilities::test_variable(&name[..]).map_or(Value::Null, |v| Value::Secret(Rc::new(Value::str(&v)))),
            _ => Value::Null,
        }),
        "Clock.sleep" => {
            let Some(Value::Dur(ns)) = args.get(1).map(Value::deref) else { return Some(dynamic("Clock.sleep needs a duration")); };
            Ok(Value::TestSleep(c, ns, Rc::new(Cell::new(false))))
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folders_are_fresh_and_removed_after_unwind() {
        let mut path = String::new();
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let supplied = Supplied::new(&[("fs".into(), "FileSystem".into())], 42).unwrap();
            if let Value::Cap(c) = &supplied.args[0].1 {
                if let Some(Value::Str(s)) = c.state.borrow().get("root") { path = s.to_string(); }
            }
            assert_eq!(std::fs::read_dir(&path).unwrap().count(), 0);
            panic!("failed case");
        }));
        assert!(!path.is_empty());
        assert!(!std::path::Path::new(&path).exists());
    }
}
