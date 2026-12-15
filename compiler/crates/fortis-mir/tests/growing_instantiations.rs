//! LR 6.10 (X-134; D-2562, D-3051): the typed IR is built beside the check, so a type that holds itself at an ever
//! larger argument must end there too. `has_drop` followed `Box[T]` holding `Box[T?]?` without end and took the
//! VM's and native code's build of such a program to tens of gigabytes; the check refuses it with E-LIM-001.
use fortis_mir::build::LibIndex;
use std::sync::mpsc;
use std::time::Duration;

fn refused_in_time(source: &'static str) -> Vec<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(fortis_mir::LIBRARY_STACK)
        .spawn(move || {
            let codes = match fortis_mir::build_source(source, "growing.ft", &LibIndex::default()) {
                Ok(_) => vec![],
                Err((records, _)) => records.iter().map(|r| r.code.clone()).collect(),
            };
            let _ = tx.send(codes);
        })
        .unwrap();
    // a build without end is a failure here, not a hang: a loaded machine finishes these in well under a minute
    rx.recv_timeout(Duration::from_secs(120)).expect("the typed IR's build of a growing type did not end")
}

#[test]
fn class_growing_by_an_optional_ends() {
    let codes = refused_in_time("class Box[T] {\n  item: T\n  next: Box[T?]?\n}\nfunc take(b: owned Box[Int]) {\n  discard move b\n}\n");
    assert!(codes.iter().any(|c| c == "E-LIM-001"), "{codes:?}");
}

#[test]
fn enum_growing_by_an_optional_ends() {
    let codes = refused_in_time("enum Chain[T] {\n  End\n  Link(value: T, next: Chain[T?])\n}\nfunc again(c: owned Chain[Int]) Chain[Int] {\n  return move c\n}\n");
    assert!(codes.iter().any(|c| c == "E-LIM-001"), "{codes:?}");
}

#[test]
fn enum_growing_by_a_list_ends() {
    let codes = refused_in_time("enum Chain[T] {\n  End\n  Link(value: T, next: Chain[List[T]])\n}\nfunc again(c: owned Chain[Int]) Chain[Int] {\n  return move c\n}\n");
    assert!(codes.iter().any(|c| c == "E-LIM-001"), "{codes:?}");
}
