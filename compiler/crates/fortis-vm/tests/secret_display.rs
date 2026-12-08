//! LR 15 (D-1143): the VM shows a secret as `Secret(` and eight hexadecimal digits of a hash keyed once per process,
//! as the interpreter and native code do, never the value; it showed `Secret(********)` for every secret.
use fortis_vm::value::{display, secret_fingerprint, Value};
use std::sync::Arc as Rc;

#[test]
fn a_secret_shows_one_process_keyed_fingerprint() {
    let shown = display(&Value::Secret(Rc::new(Value::str("hunter2"))));
    assert_eq!(shown.len(), 16);
    assert!(shown.starts_with("Secret(") && shown.ends_with(')'));
    assert!(shown[7..15].bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
    assert!(!shown.contains("hunter2"));
    assert_eq!(shown, secret_fingerprint("hunter2"));
    assert_eq!(shown, std::thread::spawn(|| secret_fingerprint("hunter2")).join().unwrap());
    assert_ne!(shown, secret_fingerprint("hunter3"));
}
