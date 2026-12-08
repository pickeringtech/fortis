//! D-2061 (LR 6.10): a generic class or enum at known type arguments has a codec of its own natively, the shape its
//! positions name, since two instantiations can be one Rust type. Rust text only, no compilation.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;

fn lower(source: &str) -> Result<String, Vec<String>> {
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "codecs".into(),
        file: "codecs.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    fortis_lower::lower(&fixture::build(source), &options).map(|l| l.main_rs).map_err(|es| es.into_iter().map(|e| e.message).collect())
}

fn shape(ty: &str) -> String {
    format!("__Codec_{}", ty.bytes().map(|b| format!("{b:02x}")).collect::<String>())
}

const HOLDER: &str = "class Holder[T] derive Codec {\n  export item: T\n}\n";

#[test]
fn each_instantiation_has_a_shape_of_its_own() {
    // one Rust type, two ranges: each field keeps its argument's refinement
    let rs = lower(&format!("{HOLDER}try func read(s: String) Int {{\n  let a = Holder[Int<0..5>].fromText(s) or fail\n  let b = Holder[Int<0..9>].fromText(s) or fail\n  return Int.wrappingAdd(a.item, b.item)\n}}\n")).unwrap();
    for (ty, hi) in [("Holder[Int<0..5>]", 5), ("Holder[Int<0..9>]", 9)] {
        let name = shape(ty);
        assert!(rs.contains(&format!("from_text_as::<{name}, ")), "{ty}: {rs}");
        let at = rs.find(&format!("impl rt::codec::Shape<__ft_486f6c646572<i64>> for {name} ")).unwrap_or_else(|| panic!("{ty}: {rs}"));
        let body = &rs[at..at + rs[at..].find("\n}\n").unwrap()];
        assert!(body.contains(&format!("hi: Some({hi})")) && body.contains("NULL_VALUE"), "{ty}: {body}");
    }
    assert!(!rs.contains("impl rt::codec::Codec for __ft_486f6c646572"), "{rs}");
}

#[test]
fn an_instantiation_is_reached_through_fields_and_collections() {
    let rs = lower(&format!("{HOLDER}class Outer derive Codec {{\n  export held: List[Holder[Bytes]]\n}}\nfunc write(o: Outer) String => o.toText()\n")).unwrap();
    let name = shape("Holder[Bytes]");
    assert!(rs.contains(&format!("enc_text_as::<rt::codec::ListOf<{name}>, _>(&self.held, out)")), "{rs}");
    assert!(rs.contains("enc_text_as::<rt::codec::AsBytes, _>(&__v.item, out)"), "{rs}");
}

#[test]
fn a_recursive_instantiation_is_refused_by_name() {
    // the interpreter and the VM stop on it: "a recursive type without indirection is outside the codec"
    let errors = lower("enum Tree[T] derive Codec {\n  Leaf\n  Node(children: List[Tree[T]], item: T)\n}\ntry func read(s: String) {\n  let t = Tree[Int].fromText(s) or fail\n  discard t\n}\n").unwrap_err();
    assert!(errors.iter().any(|e| e == "`Tree[Int]` is not Decodable natively"), "{errors:?}");
}

#[test]
fn a_type_without_parameters_keeps_its_own_codec() {
    let rs = lower("class Plain derive Codec {\n  export item: Int\n}\ntry func read(s: String) Int {\n  let p = Plain.fromText(s) or fail\n  return p.item\n}\n").unwrap();
    assert!(rs.contains("impl rt::codec::Codec for __ft_506c61696e {") && !rs.contains("__Codec_"), "{rs}");
}
