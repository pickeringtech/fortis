//! Which `observation` schemas the metric registry counts (v0.3 R12; X-930), for the VM and the native lowering, as
//! interpreter/eval.py's `counted_fields` reads them: exactly the schemas the program's `application` head lists in
//! `metrics:` (`Program::metrics`), whose labels both checkers hold to finite domains. Nothing is counted by
//! inference from field types, and a program with no head counts nothing.

use crate::model::{Program, TypeKind};

/// The labels of a counted schema, its field names in declaration order, or None when no head lists it.
pub fn counted_labels(prog: &Program, schema: &str) -> Option<Vec<String>> {
    if !prog.metrics.iter().any(|m| m == schema) {
        return None;
    }
    let def = prog.types.iter().find(|t| t.name == schema)?;
    let TypeKind::Observation { fields, .. } = &def.kind else { return None };
    Some(fields.iter().map(|(name, _, _)| name.clone()).collect())
}
