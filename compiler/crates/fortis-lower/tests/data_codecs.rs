//! D-1045: row encoders borrow classes and nominal strings exactly once.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_lower::{gen::{FnGen, Want}, Audit};
use fortis_mir::*;
use fortis_types::types::named;
use std::collections::HashMap;

#[test]
fn canonical_encoders_borrow_read_parameters_once() {
    let program = fixture::build(r#"
class Point derive Codec { export x: Int }
type Label = String
func classRead(value: Point) String => value.toText()
func nominalRead(value: Label) String => value.toText()
"#);
    for (name, ty) in [("classRead", "Point"), ("nominalRead", "Label")] {
        let function = program.functions.iter().find(|f| f.name.ends_with(name)).unwrap_or_else(|| panic!("{:?}", program.functions.iter().map(|f| &f.name).collect::<Vec<_>>()));
        let param = function.params[0].local;
        for op in [CodecOp::ToText, CodecOp::ToBytes, CodecOp::ToJson] {
            let arg = Expr::new(ExprKind::Place(Place::local(param), Use::Read), named(ty), 1);
            let expr = Expr::new(ExprKind::Codec { op, target: named(ty), arg: Box::new(arg) }, named("String"), 1);
            let mut audit = Audit::default();
            let names = HashMap::new();
            let mut gen = FnGen::new(&program, function, &mut audit, &names);
            let code = gen.expr(&expr, Want::Value);
            assert!(gen.errors.is_empty(), "{:?}", gen.errors);
            assert!(code.ends_with("(value)"), "{name}: {code}");
        }
    }
}
