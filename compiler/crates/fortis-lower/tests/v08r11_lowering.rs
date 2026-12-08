//! v0.8 review round 3 (stream R11): native lowerings out of step with the interpreter and the VM. Each behaviour runs
//! end to end in a corpus program on all three backends (conformance/programs/exec_v08r11_*.ft); these tests pin the
//! rule in the lowering.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_types::types::{int, named, named_args, Type};

fn lower(name: &str, source: &str) -> String {
    let program = fixture::build(source);
    let options = fortis_lower::Options { runtime: "../fortis-native".into(), crate_name: name.into(), file: format!("{name}.ft"), decl_files: vec![], tests: false };
    fortis_lower::lower(&program, &options).unwrap().main_rs
}

const TOK: &str = "import fortis.host { Console }\n\nenum Slot {\n  A\n  B\n}\n\nclass Tok {\n  n: Int\n  out: Shared[Console]\n  cleanup(editable self) { self.out.print(\"d${self.n}\") }\n}\n\nfunc main(console: Console) {\n  let out = Shared.create(move console)\n  discard Tok(n: 1, out: out.retain())\n}\n";

/// 7.9 (D-2000): native drop order reads the one list of owning containers that `has_drop` reads: each owned argument
/// position of each container owns a cleanup, and a `VariantMap`'s variants own none.
#[test]
fn owns_cleanup_reads_the_one_list() {
    let program = fixture::build(TOK);
    let tok = named("Tok");
    for name in fortis_types::decls::listed_containers() {
        let arity = match name.as_str() {
            "Map" | "OrderedMap" | "VariantMap" | "Array" | "FixedList" => 2,
            "FixedMap" => 3,
            _ => 1,
        };
        let with = |at: Option<usize>| -> Type {
            named_args(&name, (0..arity).map(|i| if Some(i) == at { tok.clone() } else if matches!((name.as_str(), i), ("Array" | "FixedList", 1) | ("FixedMap", 2)) { named("#2") } else { int() }).collect())
        };
        match fortis_types::decls::owned_arguments(&name) {
            Some(owned) => {
                for i in 0..arity {
                    assert_eq!(fortis_lower::owns_cleanup(&program, &with(Some(i)), &mut vec![]), owned.contains(&i), "{name} argument {i}");
                }
            }
            None => assert!(!fortis_lower::owns_cleanup(&program, &with(Some(0)), &mut vec![]), "{name} owns nothing"),
        }
    }
    assert!(fortis_lower::owns_cleanup(&program, &named_args("VariantMap", vec![named("Slot"), tok.clone()]), &mut vec![]));
    assert!(!fortis_lower::owns_cleanup(&program, &named_args("VariantMap", vec![named("Slot"), int()]), &mut vec![]));
}

/// 6.10 (D-2001): every `Bytes` position goes through `BytesCodec`: a class field below a list, an optional, a map, a
/// set, a fixed list or a newtype names its shape, as do `Bytes.fromText`, `List[Bytes]` and an optional's codec; a
/// `List[Byte]` stays the plain codec of integers.
#[test]
fn every_bytes_position_names_its_shape() {
    let source = "import fortis.host { Console }\n\ntype Token = Bytes\n\nenum Slot derive Codec {\n  Empty\n  Full(data: Bytes, more: List[Bytes])\n}\n\nclass Bag derive Codec {\n  export items: List[Bytes]\n  export maybe: Bytes?\n  export named: Map[String, Bytes]\n  export fixed: FixedList[Bytes, 2]\n  export token: Token\n  export plain: Bytes\n  export ints: List[Byte]\n}\n\nfunc bagText(b: Bag) String => b.toText()\n\nfunc slotBytes(s: Slot) Bytes => s.toBytes()\n\nrecovers func main(console: Console) {\n  let xs: List[Bytes] = List.of(\"hi\" as Bytes)\n  console.print(xs.toText())\n  let one = Bytes.fromText(\"\\\"aGk=\\\"\") catch f {\n    recover \"x\" as Bytes\n  }\n  let many = List[Bytes].fromBytes(xs.toBytes()) catch f {\n    recover List.of()\n  }\n  console.print(\"${one.byteCount()} ${many.count()}\")\n}\n";
    let code = lower("bytes", source);
    assert!(code.contains("rt::codec::enc_text_as::<rt::codec::ListOf<rt::codec::AsBytes>, _>(&self.__ft_6974656d73") || code.contains("rt::codec::enc_text_as::<rt::codec::ListOf<rt::codec::AsBytes>, _>(&self.items"), "{code}");
    assert!(code.contains("rt::codec::OptionOf<rt::codec::AsBytes>"), "{code}");
    assert!(code.contains("rt::codec::MapOf<rt::codec::Plain, rt::codec::AsBytes>"), "{code}");
    assert!(code.contains("rt::codec::field_as::<rt::codec::AsBytes, Vec<u8>>"), "a newtype of Bytes and a plain field: {code}");
    assert!(code.contains("rt::codec::to_text_as::<rt::codec::ListOf<rt::codec::AsBytes>, _>("), "{code}");
    assert!(code.contains("rt::codec::from_text_as::<rt::codec::AsBytes, Vec<u8>>("), "{code}");
    assert!(code.contains("rt::codec::from_bytes_as::<rt::codec::ListOf<rt::codec::AsBytes>, Vec<Vec<u8>>>("), "{code}");
    // a payload of an enum, too
    assert!(code.contains("rt::codec::enc_bin_as::<rt::codec::ListOf<rt::codec::AsBytes>, _>(&(*"), "{code}");
    // a `List[Byte]` is a list of integers
    assert!(code.contains("rt::codec::field::<Vec<u8>>"), "{code}");
}

/// 6.2, 6.10 (D-2002): an `Array[T, N]` decodes from exactly `N` elements: its count travels in the position's
/// refinement, whatever the capacity's spelling, at the top and below a list.
#[test]
fn an_array_position_carries_its_count() {
    let source = "import fortis.host { Console }\n\nclass Prices derive Codec {\n  export rows: List[Array[Int, 0x3]]\n}\n\nrecovers func main(console: Console) {\n  let xs = Array[Decimal, 2].fromText(\"[]\") catch f {\n    recover Array.filled(0d)\n  }\n  let p = Prices.fromText(\"{}\") catch f {\n    recover Prices(rows: List.of())\n  }\n  console.print(\"${xs.count()} ${p.rows.count()}\")\n}\n";
    let code = lower("arr", source);
    assert!(code.contains("rt::codec::Refine { count: Some(2), ..rt::codec::Refine::NONE }"), "{code}");
    assert!(code.contains("elem: Some(&rt::codec::Refine { count: Some(3), ..rt::codec::Refine::NONE })"), "{code}");
}

/// 6.9 (D-2005): a `VariantMap` literal given as an enum variant's payload is the map, `vec![(name, value), …]`, as a
/// class field's is, not a record.
#[test]
fn a_variant_map_payload_is_the_map() {
    let code = lower("vmp", include_str!("../../../../conformance/programs/exec_v08r11_variant_map_payload.ft"));
    assert!(code.contains("table: vec![(\"A\", 1i64), (\"B\", 2i64)]"), "{code}");
    assert!(!code.contains("Rec_"), "no record type for a VariantMap literal: {code}");
}
