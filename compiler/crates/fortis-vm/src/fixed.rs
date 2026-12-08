//! Fixed collections (LR 6.7). Interpreter bookkeeping shares the VM's normal ownership paths.
use crate::intrinsics::failure;
use crate::machine::*;
use crate::value::*;
fn int(v: &Value) -> R<i128> {
    v.as_int()
        .ok_or(Exit::Halt(Halt::Dynamic("expected integer".into())))
}
pub fn call(vm: &mut Vm, name: &str, a: Vec<Value>) -> R<Value> {
    if name.ends_with(".default") {
        let n = usize::try_from(int(&a[0])?)
            .map_err(|_| Exit::Halt(Halt::Dynamic("negative fixed capacity".into())))?;
        return Ok(if name == "FixedList.default" {
            Value::FixedList(shared(vec![]), n)
        } else {
            Value::Map(shared(OrderedMap {
                capacity: Some(n),
                ..Default::default()
            }))
        });
    }
    if let Value::FixedList(xs, capacity) = &a[0] {
        return Ok(match name {
            "FixedList.count" => Value::Int(xs.borrow().len() as i128),
            "FixedList.asView" => a[0].clone(),
            "FixedList.pop" => xs
                .borrow_mut()
                .pop()
                .map(Value::present)
                .unwrap_or(Value::Null),
            "FixedList.push" => {
                if xs.borrow().len() == *capacity {
                    vm.destroy(a[1].clone())?;
                    failure("collection.full", vec![])
                } else {
                    xs.borrow_mut().push(a[1].clone());
                    Value::Void
                }
            }
            "FixedList.get" | "FixedList.at" | "FixedList.set" => {
                let i = int(&a[1])?;
                let valid = i >= 0 && (i as usize) < xs.borrow().len();
                if !valid {
                    if name == "FixedList.set" {
                        vm.destroy(a[2].clone())?;
                    }
                    if name == "FixedList.get" {
                        Value::Null
                    } else {
                        failure("collection.index", vec![("index", Value::Int(i))])
                    }
                } else if name == "FixedList.set" {
                    let old = std::mem::replace(&mut xs.borrow_mut()[i as usize], a[2].clone());
                    vm.destroy(old)?;
                    Value::Void
                } else {
                    let x = xs.borrow()[i as usize].clone();
                    if name == "FixedList.get" {
                        x.present()
                    } else {
                        x
                    }
                }
            }
            _ => return dynamic(name),
        });
    }
    if let Value::Map(m) = &a[0] {
        if name == "FixedMap.count" {
            return Ok(Value::Int(m.borrow().len() as i128));
        }
        if name == "FixedMap.keys" || name == "FixedMap.values" {
            let m = m.borrow();
            return Ok(Value::FixedList(
                shared(
                    m.entries
                        .iter()
                        .map(|(k, v)| deep_copy(if name == "FixedMap.keys" { k } else { v }))
                        .collect(),
                ),
                m.capacity.unwrap(),
            ));
        }
        let entries = m.borrow().entries.clone();
        let mut at = None;
        for (i, (k, _)) in entries.iter().enumerate() {
            if vm.equal(k, &a[1])? {
                at = Some(i);
                break;
            }
        }
        return Ok(match name {
            "FixedMap.get" => at
                .map(|i| entries[i].1.clone().present())
                .unwrap_or(Value::Null),
            "FixedMap.containsKey" => Value::Bool(at.is_some()),
            "FixedMap.remove" => {
                if let Some(i) = at {
                    let (k, v) = m.borrow_mut().remove_at(i);
                    vm.destroy(k)?;
                    v.present()
                } else {
                    Value::Null
                }
            }
            "FixedMap.set" => {
                if let Some(i) = at {
                    let old = std::mem::replace(&mut m.borrow_mut().entries[i].1, a[2].clone());
                    vm.destroy(old)?;
                    vm.destroy(a[1].clone())?;
                    Value::Void
                } else if entries.len() == m.borrow().capacity.unwrap() {
                    vm.destroy(a[2].clone())?;
                    vm.destroy(a[1].clone())?;
                    failure("collection.full", vec![])
                } else {
                    m.borrow_mut().entries.push((a[1].clone(), a[2].clone()));
                    Value::Void
                }
            }
            _ => return dynamic(name),
        });
    }
    dynamic(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn operations_preserve_capacity_and_order() {
        let prog = fortis_mir::model::Program::default();
        let mut vm = Vm::new(&prog, "fixed.ft");
        let list = call(&mut vm, "FixedList.default", vec![Value::Int(1)]).unwrap();
        call(&mut vm, "FixedList.push", vec![list.clone(), Value::Null]).unwrap();
        let full = call(&mut vm, "FixedList.push", vec![list.clone(), Value::Int(2)]).unwrap();
        assert!(matches!(full, Value::Failure(f) if &*f.borrow().code == "collection.full"));
        assert!(matches!(
            call(&mut vm, "FixedList.get", vec![list.clone(), Value::Int(0)]).unwrap(),
            Value::Present(_)
        ));
        let copied = deep_copy(&list);
        call(&mut vm, "FixedList.pop", vec![copied.clone()]).unwrap();
        assert_eq!(display(&list), "[null]");
        assert_eq!(display(&copied), "[]");
        let m = call(&mut vm, "FixedMap.default", vec![Value::Int(2)]).unwrap();
        for (k, v) in [(2, 20), (1, 10), (2, 21)] {
            call(
                &mut vm,
                "FixedMap.set",
                vec![m.clone(), Value::Int(k), Value::Int(v)],
            )
            .unwrap();
        }
        assert_eq!(display(&m), "{2: 21, 1: 10}");
        assert_eq!(
            display(&call(&mut vm, "FixedMap.keys", vec![m.clone()]).unwrap()),
            "[2, 1]"
        );
        assert_eq!(
            display(&call(&mut vm, "FixedMap.values", vec![m.clone()]).unwrap()),
            "[21, 10]"
        );
        assert_eq!(
            display(&call(&mut vm, "FixedMap.remove", vec![m.clone(), Value::Int(2)]).unwrap()),
            "21"
        );
        assert_eq!(display(&deep_copy(&m)), "{1: 10}");
        assert!(vm.equal(&m, &deep_copy(&m)).unwrap());
    }
    #[test]
    fn codec_bounds_and_tags() {
        use fortis_types::types::{named, named_args};
        let prog = fortis_mir::model::Program::default();
        let mut vm = Vm::new(&prog, "fixed.ft");
        let t = named_args("FixedList", vec![named("Int"), named("#2")]);
        let x = vm.decode_json_text(&t, "[3,1]", false).unwrap();
        assert_eq!(display(&x), "[3, 1]");
        assert!(matches!(
            vm.decode_json_text(&t, "[1,2,3]", false).unwrap(),
            Value::Failure(_)
        ));
        assert_eq!(
            crate::codec::to_bytes(&prog, &x).unwrap(),
            vec![b'F', b'T', b'B', 1, 8, 2, 3, 6, 3, 2]
        );
        let t = named_args("FixedMap", vec![named("Int"), named("Int"), named("#1")]);
        assert!(matches!(
            vm.decode_json_text(&t, "[[1,2],[2,3]]", false).unwrap(),
            Value::Failure(_)
        ));
        assert!(matches!(
            vm.decode_json_text(&t, "[[1,2],[1,3]]", false).unwrap(),
            Value::Failure(_)
        ));
    }
}
