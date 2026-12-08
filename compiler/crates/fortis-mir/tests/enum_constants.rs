//! D-2029 (LR 9.3): an enum's associated constants are lowered as a class's, program constants named `Enum.name` that
//! the VM and native code read; before, only a class's were, so the VM stopped at `no constant` and native code did
//! not build.
#[test]
fn an_enum_s_associated_constants_are_program_constants() {
    let source = "enum Shape {\n  Dot\n  Line\n\n  export const unit = 1\n  const limit: Int<0..100> = 10\n  const origin: Shape = Dot\n}\n\nclass Box {\n  n: Int\n\n  const size = 2\n}\n\nfunc main() {\n}\n";
    let program = fortis_mir::build_source(source, "unit.ft", &Default::default()).unwrap_or_else(|(records, errors)| panic!("{records:?} {errors:?}"));
    let mut names: Vec<&str> = program.consts.iter().map(|c| c.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Box.size", "Shape.limit", "Shape.origin", "Shape.unit"]);
}
