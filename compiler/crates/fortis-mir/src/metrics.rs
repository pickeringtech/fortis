//! Which `observation` schemas the metric registry counts (v0.3 R12; X-930), for the VM and the native lowering, as
//! interpreter/eval.py's `counted_fields` reads them: exactly the schemas the program's `application` head lists in
//! `metrics:` (`Program::metrics`), whose labels both checkers hold to finite domains. Nothing is counted by
//! inference from field types, and a program with no head counts nothing.

use crate::model::{Program, TypeKind};

/// The name a schema has in its records, its telemetry and its counter: the name as declared (LR 13). The IR keeps a
/// schema that shares a core type's name apart as `Duration@main` (D-2345), and that key never leaves the program
/// (D-2370); interpreter/eval.py's `declared_schema`.
pub fn declared(schema: &str) -> &str {
    schema.split('@').next().unwrap_or(schema)
}

/// The labels of a counted schema, its field names in declaration order, or None when no head lists it.
pub fn counted_labels(prog: &Program, schema: &str) -> Option<Vec<String>> {
    if !prog.metrics.iter().any(|m| m == schema) {
        return None;
    }
    let def = prog.types.iter().find(|t| t.name == schema)?;
    let TypeKind::Observation { fields, .. } = &def.kind else { return None };
    Some(fields.iter().map(|(name, _, _)| name.clone()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_that_keeps_a_schema_apart_is_not_its_name() {
        // D-2370: `observation Duration` is `Duration@main` in the IR, beside the core type, and `Duration` outside it
        assert_eq!(declared("Duration@main"), "Duration");
        assert_eq!(declared("Duration@shop.events"), "Duration");
        assert_eq!(declared("OrderPlaced"), "OrderPlaced");
    }
}
