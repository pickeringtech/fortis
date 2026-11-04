use fortis_native::{drop_loan_payload, MaybeOwned, trace};
use std::{cell::RefCell, rc::Rc};

struct Token(Rc<RefCell<Vec<&'static str>>>, &'static str);
impl Drop for Token { fn drop(&mut self) { self.0.borrow_mut().push(self.1); } }

#[test]
fn only_owned_payloads_drop_and_trace_in_call_order() {
    trace::set_tracing(true);
    trace::take();
    let events = Rc::new(RefCell::new(vec![]));
    let owner = Token(events.clone(), "owner");
    drop_loan_payload(&owner, Some("Token"));
    drop_loan_payload(MaybeOwned::Borrowed(&owner), Some("Token"));
    drop_loan_payload(None::<MaybeOwned<'_, Token>>, Some("Token"));
    assert!(events.borrow().is_empty());
    assert!(trace::take().is_empty());
    drop_loan_payload(Some(MaybeOwned::Owned(Token(events.clone(), "second"))), Some("Token"));
    drop_loan_payload(MaybeOwned::Owned(Token(events.clone(), "first")), None);
    assert_eq!(*events.borrow(), ["second", "first"]);
    assert_eq!(trace::take(), ["drop Token"]);
    drop(owner);
    assert_eq!(*events.borrow(), ["second", "first", "owner"]);
    trace::set_tracing(false);
}

#[test]
fn mutable_loans_and_text_holders_end_without_owned_class_events() {
    let mut value = 7;
    drop_loan_payload(&mut value, None);
    assert_eq!(value, 7);
    drop_loan_payload(std::borrow::Cow::Borrowed("text"), None);
    drop_loan_payload(std::borrow::Cow::<'_, str>::Owned("text".into()), None);
}
