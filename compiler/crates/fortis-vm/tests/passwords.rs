//! Fixed password vectors pass through the actual VM intrinsic boundary.
#![cfg(feature = "http")]
use fortis_vm::{intrinsics, machine::Vm, value::{Value, shared, Obj}, sync::Rc};
use fortis_mir::model::Program;
#[test]
fn password_vectors_and_vm_hash() {
    let prog = Program::default(); let mut vm = Vm::new(&prog, "password-vectors");
    for row in fortis_testkit::read_cases("security/passwords.json") {
        let hash = row.input.get("hash").unwrap().as_str().unwrap();
        let password = row.input.get("password").unwrap().as_str().unwrap();
        let object = Value::Obj(shared(Obj::new(Rc::from("PasswordHash"), vec![(Rc::from("value"),Value::str(hash))])));
        let secret = Value::Secret(Rc::new(Value::str(password)));
        let result = intrinsics::call(&mut vm, "PasswordHash.matches", vec![object,secret]).unwrap_or_else(|_| panic!("intrinsic refused"));
        assert_eq!(fortis_vm::value::display(&result),row.expect.to_line(),"{}",row.name);
    }
    let result = intrinsics::call(&mut vm, "Passwords.hash", vec![Value::Secret(Rc::new(Value::str("correct horse 🐴")))]).unwrap_or_else(|_| panic!("hash refused"));
    let hash = fortis_vm::value::display(&result);
    assert!(fortis_runtime::passwords::matches(&hash,"correct horse 🐴"));
    if std::env::var_os("FORTIS_PASSWORD_VECTOR").is_some() { println!("vm-vector:{hash}"); }
}
