//! v0.8 review round 4 (stream P5-runtime): the VM out of step with the interpreter. Each behaviour runs end to end in
//! a corpus program on all three backends (conformance/programs/exec_v08p5_*.ft); these tests run the same programs
//! on the VM against their pinned output, and pin the rule where it lives.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_vm::value::{freeze, Value};
use std::sync::Arc as Rc;

fn run(name: &str, source: &str) -> fortis_vm::Observed {
    let program = fixture::build(source);
    let observed = fortis_vm::run_main(&program, name, &[], &Default::default());
    assert_eq!(observed.exit_code, 0, "{}", observed.text);
    observed
}

const TOK: &str = "import fortis.host { Console }\n\nenum Slot {\n  A\n  B\n}\n\nclass Tok {\n  n: Int\n  out: Shared[Console]\n  cleanup(editable self) {\n    self.out.print(\"d${self.n}\")\n    self.n = 999\n  }\n  func value(self) Int => self.n\n  func me(self) Tok from self => alias self\n}\n\nfunc t(n: Int, out: Shared[Console]) Tok => Tok(n: n, out: out.retain())\n\nfunc optT(out: Shared[Console], base: Int<0..90>) Tok? => t(base, out)\n\nfunc optV(out: Shared[Console], base: Int<0..90>) VariantMap[Slot, Tok]? => { A: t(base, out), B: t(base + 1, out) }\n\nfunc optM(out: Shared[Console], base: Int<0..90>) Map[String, Tok]? {\n  let mut m: Map[String, Tok] = Map.default()\n  m.set(\"k\", t(base, out))\n  return m\n}\n\nfunc main(console: Console) {\n  let out = Shared.create(move console)\n  out.print(\"value ${optT(out, 10)?.value() ?? 0}\")\n  out.print(\"me ${optT(out, 12)?.me()?.n ?? 0}\")\n  out.print(\"vmap ${optV(out, 18)?.get(B)?.n ?? 0}\")\n  out.print(\"map ${optM(out, 20)?.get(\"k\")?.n ?? 0}\")\n  let x = optV(out, 22)?.get(A)?.n ?? 0\n  out.print(\"let ${x}\")\n  out.print(\"done\")\n}\n";

/// 7.9 (D-2055): a `?.` call's fresh receiver is destroyed at the end of the statement, after its result is read, and
/// a receiver the result aliases is destroyed too, once.
#[test]
fn an_optional_receiver_lives_to_the_end_of_its_statement() {
    let observed = run("orx.ft", TOK);
    assert_eq!(observed.out, ["value 10", "d10", "me 12", "d12", "vmap 19", "d18", "d19", "map 20", "d20", "d22", "d23", "let 22", "done"]);
}

/// 6.10 (D-2056): `Bytes` is a key by its content.
#[test]
fn bytes_freeze_by_content() {
    let a = freeze(&Value::Bytes(Rc::new(b"ab".to_vec()))).unwrap();
    let b = freeze(&Value::Bytes(Rc::new(b"ab".to_vec()))).unwrap();
    let c = freeze(&Value::Bytes(Rc::new(b"ac".to_vec()))).unwrap();
    assert_eq!(a, b);
    assert_ne!(a, c);
    let present = freeze(&Value::Present(Rc::new(Value::Bytes(Rc::new(vec![0]))))).unwrap();
    assert_ne!(present, freeze(&Value::Bytes(Rc::new(vec![0]))).unwrap());
    let source = "import fortis.host { Console }\n\nrecovers func main(console: Console) {\n  let s = Set[Bytes].fromText(\"[\\\"YQ==\\\",\\\"Yg==\\\"]\") catch f {\n    report f\n    recover Set.default()\n  }\n  let mt = Map[Bytes, Int].fromText(\"[[\\\"YQ==\\\",1]]\") catch f {\n    report f\n    recover Map.default()\n  }\n  let m = Map[Bytes, Int].fromBytes(mt.toBytes()) catch f {\n    report f\n    recover Map.default()\n  }\n  let d = Set[Bytes].fromText(\"[\\\"YQ==\\\",\\\"YQ==\\\"]\") catch f {\n    console.print(\"dup ${f.code}\")\n    recover Set.default()\n  }\n  let has = s.contains(\"a\" as Bytes)\n  console.print(\"${s.count()} ${has} ${m.count()} ${d.count()}\")\n}\n";
    let observed = run("bk.ft", source);
    assert_eq!(observed.out, ["dup codec.invalid", "2 true 1 0"], "{:?}", observed.failure_lines);
    assert!(observed.failure_lines.is_empty(), "{:?}", observed.failure_lines);
}

/// 6.10 (D-2057): an integer past `i128` is named by its value's canonical text. A leading zero or a `+` is no JSON
/// number, so that spelling is malformed input, named as written (RFC 8259; D-1805).
#[test]
fn a_wide_integer_is_named_by_its_value() {
    let source = "import fortis.host { Console }\n\nrecovers func main(console: Console) {\n  for text in List[String].of(\"170141183460469231731687303715884105728\", \"-170141183460469231731687303715884105729\", \"000170141183460469231731687303715884105728\") {\n    let x = Int.fromText(text) catch f {\n      report f\n      recover 0\n    }\n    console.print(\"t ${x}\")\n  }\n}\n";
    let observed = run("wi.ft", source);
    let lines = observed.failure_lines.join("\n");
    assert_eq!(observed.failure_lines.len(), 3, "{lines}");
    assert_eq!(lines.matches("\"170141183460469231731687303715884105728 does not fit").count(), 1, "{lines}");
    assert!(lines.contains("\"-170141183460469231731687303715884105729 does not fit"), "{lines}");
    assert!(lines.contains("bad number \\\"000170141183460469231731687303715884105728\\\""), "{lines}");
}

/// 6.10 (D-2059): a `Float32`'s text is its own shortest digits, at the top and in a field.
#[test]
fn a_float32_text_is_its_shortest_digits() {
    let source = "import fortis.host { Console }\n\nclass P derive Codec {\n  export a: Float32\n  export b: List[Float32]\n}\n\nfunc main(console: Console) {\n  let x = 0.1f32\n  console.print(x.toText())\n  console.print(P(a: 0.00024414062f32, b: List.of(3.3f32)).toText())\n}\n";
    let observed = run("f32.ft", source);
    assert_eq!(observed.out, ["0.1", "{\"a\":0.00024414062,\"b\":[3.3]}"]);
}
