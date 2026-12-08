//! `Config.load` in natively lowered programs (Platform 10.1; v0.3 R8, X-905): the inputs from the capabilities and
//! the loader core of fortis-runtime. The lowering supplies the class's schema and builds the class from the tree.

pub use fortis_runtime::config::{Field, Kind, Schema, Tree, Value as V};

use crate::failure::{Dyn, Failure, Outcome};
use crate::host::{Environment, FileSystem};

/// The configuration the schema describes, from the layers; a failure carries the key, the layer and the reason.
pub fn load<A: AsRef<[String]> + ?Sized>(schema: &Schema, environment: &Environment, files: &FileSystem, args: &A) -> Outcome<Tree> {
    let read = |path: &str| files.config_file(path);
    let readable = || files.config_world_readable(".env");
    let inputs = fortis_runtime::config::Inputs { environment: environment.config_variables(), read: &read, dotenv_world_readable: &readable, args: args.as_ref().to_vec() };
    fortis_runtime::config::load(schema, &inputs).map_err(|f| {
        Failure::new(f.code, "").with("key", Dyn::Str(f.key)).with("source", Dyn::Str(f.source)).with("reason", Dyn::Str(f.reason))
    })
}

/// What the layers set for field `name`.
pub fn get<'t>(tree: &'t Tree, name: &str) -> Option<&'t V> {
    tree.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

/// The text of a string field no layer set, which its initialiser gave: userinfo there fails the load as
/// `config.credential` (X-953, D-1142). `path` is the field's names from the root; the check runs only when no layer
/// set the field.
pub fn initialised(tree: &Tree, path: &[&str], text: &str) -> Outcome<()> {
    if fortis_runtime::config::set_at(tree, path) {
        return Ok(());
    }
    fortis_runtime::config::initialised_text(&path.join("."), text).map_err(|f| {
        Failure::new(f.code, "").with("key", Dyn::Str(f.key)).with("source", Dyn::Str(f.source)).with("reason", Dyn::Str(f.reason))
    })
}

/// A required field the loader left unset: the loader never does (a runtime invariant).
pub fn absent<T>() -> T {
    crate::defect("runtime_invariant")
}
