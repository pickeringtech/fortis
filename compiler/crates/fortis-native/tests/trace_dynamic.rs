//! D-959: destroying a `dynamic` value announces the class behind it when that class declares `cleanup`, as the
//! interpreter announces the instance it drops; a field's cleanup inside a class without one is not announced.
use fortis_native::trace;
use fortis_native::Show;

trait Getter: Show {
    fn get(&self) -> i64;
}

struct Res;
struct Wrap {
    _r: Res,
}

impl Show for Res {
    fn show(&self) -> String {
        "Res".into()
    }
}
impl Show for Wrap {
    fn show(&self) -> String {
        "Wrap".into()
    }
}
impl Getter for Res {
    fn get(&self) -> i64 {
        2
    }
}
impl Getter for Wrap {
    fn get(&self) -> i64 {
        3
    }
}
impl Drop for Res {
    fn drop(&mut self) {
        trace::announce_generic(::std::any::type_name::<Self>(), "drop Res");
    }
}

#[test]
fn a_dynamic_value_announces_its_own_cleanup_only() {
    trace::set_tracing(true);
    let _ = trace::take();
    let own: Box<dyn Getter> = Box::new(Res);
    assert_eq!(own.get(), 2);
    trace::drop_dynamic(own);
    assert_eq!(trace::take(), vec!["drop Res".to_string()]);
    let wrapped: Box<dyn Getter> = Box::new(Wrap { _r: Res });
    assert_eq!(wrapped.get(), 3);
    trace::drop_dynamic(wrapped);
    assert_eq!(trace::take(), Vec::<String>::new());
    // a plain drop of the same value records nothing: the class's own drop site would name it
    drop(Box::new(Res) as Box<dyn Getter>);
    assert_eq!(trace::take(), Vec::<String>::new());
    trace::set_tracing(false);
}

#[test]
fn the_name_is_the_value_behind_the_interface() {
    let v: Box<dyn Getter> = Box::new(Res);
    assert!(Show::value_type_name(&*v).ends_with("Res"));
    assert!(Show::value_type_name(&v).contains("Box"));
}
