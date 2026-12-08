//! A refused model still formats, without losing a member, a comment or grouping (LR 16, X-970).
#[test]
fn model_layout_preserves_tree_and_is_idempotent() {
    for case in fortis_testkit::read_cases("data/models.json") {
        let source = case.input.get("source").unwrap().as_str().unwrap();
        let formatted = fortis_fmt::format(source);
        if !case.expect.get("parse").unwrap().as_bool().unwrap() {
            assert!(formatted.is_err(), "{}", case.name);
            continue;
        }
        let formatted = formatted.unwrap();
        assert_eq!(fortis_fmt::format(&formatted).unwrap(), formatted);
        let before = fortis_syntax::parse_module(source).unwrap();
        let after = fortis_syntax::parse_module(&formatted).unwrap();
        assert_eq!(fortis_fmt::shape(&before.root, &before.toks), fortis_fmt::shape(&after.root, &after.toks));
    }
    let source = "export model Item {\n table:\"items\" // table\n      key id:Int\n stock:Int=0\n export pure func inStock(self) Bool=>self.stock>0\n}\n";
    let wanted = "export model Item {\n  table: \"items\" // table\n  key id: Int\n  stock: Int = 0\n  export pure func inStock(self) Bool => self.stock > 0\n}\n";
    assert_eq!(fortis_fmt::format(source).unwrap(), wanted);
}
