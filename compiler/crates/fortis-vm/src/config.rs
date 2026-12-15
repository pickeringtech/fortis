//! `Config.load` on the VM (Platform 10.1; v0.3 R8, X-905): the configuration class's shape from the program
//! (fortis-mir's `config`), the inputs from the capabilities, the loader core of fortis-runtime, and the class built
//! from what the layers set, an absent field taking its initialiser as the canonical decoder does.

use fortis_mir::config::{FieldKind, Leaf, Shape};
use fortis_runtime::config as core;
use fortis_types::types::Type;

use crate::machine::{dynamic, Frame, Vm, R};
use crate::sync::Rc;
use crate::value::{shared, Obj, Value};

thread_local! {
    /// The type of each `Config.load` call being evaluated, innermost last: the call's `Outcome[T]` (its arguments
    /// are evaluated between the push and the intrinsic).
    static TARGETS: std::cell::RefCell<Vec<Type>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Marks a `Config.load` call of type `ty` until the returned depth is restored with [`leave`].
pub fn enter(ty: &Type) -> usize {
    TARGETS.with(|t| {
        let mut t = t.borrow_mut();
        t.push(ty.clone());
        t.len() - 1
    })
}

pub fn leave(depth: usize) {
    TARGETS.with(|t| t.borrow_mut().truncate(depth));
}

fn schema(fields: &[fortis_mir::config::ShapeField]) -> Vec<core::Field> {
    fields
        .iter()
        .map(|f| core::Field {
            name: f.name.clone(),
            kind: match &f.kind {
                FieldKind::Leaf(Leaf::Bool) => core::Kind::Bool,
                FieldKind::Leaf(Leaf::Int { lo, hi, .. }) => core::Kind::Int { lo: *lo, hi: *hi },
                FieldKind::Leaf(Leaf::Str { lo, hi }) => core::Kind::Str { lo: *lo, hi: *hi },
                FieldKind::Leaf(Leaf::Secret) => core::Kind::Secret,
                FieldKind::Section(s) => core::Kind::Section(schema(&s.fields)),
            },
            optional: f.optional,
            default: f.default.is_some(),
        })
        .collect()
}

fn text_of(v: &Value) -> Option<String> {
    match v.deref() {
        Value::Str(s) | Value::Scalar(s) => Some(s.to_string()),
        _ => None,
    }
}

/// `Config.load(environment, files, args)`: the loaded class, or a `config.*` failure value.
pub fn load(vm: &mut Vm, a: &[Value]) -> R<Value> {
    let Some(ty) = TARGETS.with(|t| t.borrow().last().cloned()) else { return dynamic("Config.load without its type") };
    let shape = match fortis_mir::config::shape(vm.prog, fortis_mir::config::target(&ty)) {
        Ok(s) => s,
        Err(m) => return dynamic(m),
    };
    let (Some(Value::Cap(env)), Some(Value::Cap(fs))) = (a.first().map(Value::deref), a.get(1).map(Value::deref)) else {
        return dynamic("Config.load needs an Environment and a FileSystem");
    };
    // a test's Environment holds only what the test command passed with `--env` (14, X-817; P-Q4, X-1407)
    let test_env = matches!(env.state.borrow().get("test"), Some(Value::Bool(true)));
    let environment = if test_env { fortis_runtime::test_capabilities::test_variables() } else { core::process_environment() };
    let root = match fs.state.borrow().get("root") {
        Some(Value::Str(r)) => Some(r.to_string()),
        _ => None,
    };
    let full = |path: &str| root.as_deref().and_then(|r| fortis_runtime::test_capabilities::confined(std::path::Path::new(r), path));
    // each layer is opened below the root without following a link (D-1305); a host that cannot do that refuses
    if root.is_some() && !fortis_runtime::test_capabilities::supported() {
        return dynamic(fortis_runtime::test_capabilities::UNSUPPORTED);
    }
    let read = |path: &str| {
        let Some(r) = root.as_deref() else { return core::FileText::Missing };
        let mut bytes = Vec::new();
        match fortis_runtime::test_capabilities::open_read(std::path::Path::new(r), path).map(|mut file| std::io::Read::read_to_end(&mut file, &mut bytes)) {
            Ok(Ok(_)) => match String::from_utf8(bytes) {
                Ok(t) => core::FileText::Text(t),
                Err(_) => core::FileText::NotText,
            },
            _ => core::FileText::Missing,
        }
    };
    let readable = || match (&root, full(".env")) {
        (Some(r), Some(p)) => core::world_readable(&p, std::path::Path::new(r)),
        _ => false,
    };
    let args: Vec<String> = match a.get(2).map(Value::deref) {
        Some(Value::List(xs)) | Some(Value::Array(xs)) => xs.borrow().iter().filter_map(text_of).collect(),
        _ => return dynamic("Config.load needs its arguments as a list of text"),
    };
    let schema = core::Schema { fields: schema(&shape.fields) };
    let loaded = core::load(&schema, &core::Inputs { environment, read: &read, dotenv_world_readable: &readable, args });
    let failed = |f: core::ConfigFailure| Ok(crate::intrinsics::failure(f.code, vec![("key", Value::str(&f.key)), ("source", Value::str(&f.source)), ("reason", Value::str(&f.reason))]));
    match loaded {
        Ok(tree) => {
            let built = build(vm, &shape, &tree)?;
            match initialised(&shape, &built, &tree, &mut vec![]) {
                Ok(()) => Ok(built),
                Err(f) => failed(f),
            }
        }
        Err(f) => failed(f),
    }
}

fn obj_field(value: &Value, name: &str) -> Option<Value> {
    match value.deref() {
        Value::Obj(o) => o.borrow().get(name).cloned(),
        _ => None,
    }
}

/// The string fields of the built class that no layer set, whose text an initialiser gave: userinfo there fails
/// the load (X-953, D-1142), in declaration order, as the other backends check them.
fn initialised(shape: &Shape, value: &Value, tree: &core::Tree, path: &mut Vec<String>) -> Result<(), core::ConfigFailure> {
    for f in &shape.fields {
        path.push(f.name.clone());
        let field = obj_field(value, &f.name);
        let r = match (&f.kind, field) {
            (FieldKind::Section(s), Some(v)) => initialised(s, &v, tree, path),
            (FieldKind::Leaf(Leaf::Str { .. }), Some(v)) => match text_of(&v) {
                Some(t) if !core::set_at(tree, &path.iter().map(String::as_str).collect::<Vec<_>>()) => core::initialised_text(&path.join("."), &t),
                _ => Ok(()),
            },
            _ => Ok(()),
        };
        path.pop();
        r?;
    }
    Ok(())
}

fn initialiser(vm: &mut Vm, e: &fortis_mir::model::Expr) -> R<Value> {
    let mut fr = Frame { locals: vec![], func: 0, consumed: None, lent: std::collections::HashSet::new(), owned: std::collections::HashSet::new(), ret_lent: true, live: Vec::new(), held: Default::default() };
    vm.eval(&mut fr, e)
}

/// The class from what the layers set: a set leaf its value, an absent one its initialiser or null, a visited
/// section built the same way, an unvisited one its initialiser.
fn build(vm: &mut Vm, shape: &Shape, tree: &core::Tree) -> R<Value> {
    let mut fields = Vec::with_capacity(shape.fields.len());
    for f in &shape.fields {
        let got = tree.iter().find(|(n, _)| *n == f.name).map(|(_, v)| v);
        let v = match (got, &f.kind) {
            (Some(core::Value::Section(sub)), FieldKind::Section(s)) => build(vm, s, sub)?,
            (Some(core::Value::Bool(b)), _) => Value::Bool(*b),
            (Some(core::Value::Int(n)), _) => Value::Int(*n),
            (Some(core::Value::Str(s)), _) => Value::str(s),
            (Some(core::Value::Secret(s)), _) => Value::Secret(Rc::new(Value::str(s))),
            (Some(_), _) => return dynamic("a configuration value of the wrong kind"),
            (None, _) => match &f.default {
                Some(e) => initialiser(vm, e)?,
                None if f.optional => Value::Null,
                None => return dynamic(format!("configuration field {} has no value", f.name)),
            },
        };
        fields.push((Rc::from(f.name.as_str()), v));
    }
    Ok(Value::Obj(shared(Obj::new(Rc::from(shape.class.as_str()), fields))))
}
