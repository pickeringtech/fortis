//! The same typed runtime shapes used by Python and the VM must lower to safe Rust.
#[path = "../../../../tests/rust/backend_fixture.rs"]
mod fixture;
use fortis_testkit::Json;

fn lower(source: &str) -> String {
    let program = fixture::build(source);
    let options = fortis_lower::Options {
        runtime: "../fortis-native".into(),
        crate_name: "rc1".into(),
        file: "rc1.ft".into(),
        decl_files: vec![],
        tests: false,
    };
    let lowered = fortis_lower::lower(&program, &options)
        .unwrap_or_else(|_| panic!("failed to lower {source}"));
    lowered.main_rs
}
fn check(input: &Json, _expect: &Json) {
    assert!(lower(input.get("source").unwrap().as_str().unwrap()).contains("#![forbid(unsafe_code)]"));
}
#[test]
fn optional_lookup_keeps_the_element_layer() {
    let code = lower("func value(xs: List[Int?]) Int? { let v = xs.get(0)\n return copy v ?? 0 }");
    assert!(code.contains("list_get_ref"));
    assert!(!code.contains(".and_then("), "{code}");
}

fortis_testkit::case_tests!("runtime/optional_layers.json", check;
    absent,
    inner_absent,
    inner_present,
    assignment,
    binding,
    argument,
    return_value,
    field,
    list_element,
    generic_first,
    generic_wrap,
    map_get,
    coalesce,
    if_layers,
    if_inner,
    equality_print,
    grouped_injection,
    branch_injection,
    field_narrow,
    copy_narrow,
    optional_map,
    cursor,
    pop,
    map_remove,
    three_layers,
    guard_layers,
    joined_layers,
    text_layers,
    map_keys,
    lazy_inner,
    optional_field,
    cross_depth_equality,
    generic_equality,
    inferred_generic_join,
    outcome_layers,
    consuming_cursor,
    optional_outcome,
    list_lookup_layers,
    named_optional_null,
    optional_or_fail,
    null_context_binding_2,
    null_context_argument_2,
    null_context_return_2,
    null_context_field_2,
    null_context_list_2,
    null_context_wrap_2,
    null_context_first_2,
    null_context_fallback_2,
    null_context_match_2,
    null_context_binding_3,
    null_context_argument_3,
    null_context_return_3,
    null_context_field_3,
    null_context_list_3,
    null_context_wrap_3,
    null_context_first_3,
    null_context_fallback_3,
    null_context_match_3,
    null_context_binding_4,
    null_context_argument_4,
    null_context_return_4,
    null_context_field_4,
    null_context_list_4,
    null_context_wrap_4,
    null_context_first_4,
    null_context_fallback_4,
    null_context_match_4,
    map_null_depth_1,
    map_null_depth_2,
    map_null_depth_3,
    map_null_depth_3_same
);

/// Stream B5's native optional units (LR 6.8, 7.6): optional results retain their tag while lending their payload.
/// They live in this test binary rather than their own file, because every integration test file is a separate
/// executable, and the instrumented coverage build must not link another one.
mod native_optionals_b5 {
    use super::fixture;

    fn lower(source: &str) -> String {
        let p = fixture::build(source);
        fortis_lower::lower(&p, &fortis_lower::Options {
            runtime: "../fortis-native".into(), crate_name: "b5".into(),
            file: "b5.ft".into(), decl_files: vec![], tests: false,
        }).unwrap().main_rs
    }

    #[test]
    fn generic_optional_return_lends_the_payload() {
        let text = lower("func first[T](xs: List[T]) T? from xs { return xs.get(0) }\nfunc main() { let xs = List.of(1)\n discard first(alias xs) }");
        assert!(text.contains("-> Option<&'xs __ft_54>"), "{text}");
        assert!(!text.contains("return &rt::collections::list_get_ref"), "{text}");
        assert!(text.contains("first(&xs).copied()"), "{text}");
    }

    #[test]
    fn stored_optional_return_keeps_the_loan() {
        let text = lower("func first[T](xs: List[T]) T? from xs { return xs.get(0) }\nfunc again[T](xs: List[T]) T? from xs { let got = first(alias xs)\n return got }\nfunc main() { let xs = List.of(\"a\" as String)\n discard again(alias xs) }");
        assert!(text.contains("let mut got = first(xs)"), "{text}");
        assert!(text.contains("return got;"), "{text}");
    }

    #[test]
    fn optional_method_result_lends_from_self() {
        let text = lower("class Bag[T] { items: List[T]\n func first(self) T? from self { return self.items.get(0) } }\nfunc main() { let b = Bag(items: List.of(1))\n discard b.first() }");
        assert!(text.contains("fn first<'self_>(&self) -> Option<&__ft_54>"), "{text}");
    }

    #[test]
    fn nested_optional_read_lends_the_whole_inner_optional() {
        let text = lower("func size(x: (String?)?) Int { return match x { present(y) => match y { present(s) => s.scalarCount()\n null => 7 }\n null => 9 } }\nfunc main() { discard size(present(null)) }");
        assert!(text.contains("x: Option<&Option<String>>"), "{text}");
    }

    #[test]
    fn narrowed_nested_read_removes_each_present_layer() {
        let text = lower("func size(x: (String?)?) Int { if x != null { if x != null { return x.scalarCount() }\n return 7 }\n return 9 }\nfunc main() { discard size(present(null)) }");
        assert!(text.contains("x.unwrap().as_ref().unwrap()"), "{text}");
    }

    #[test]
    fn narrowed_optional_read_coalesces_the_remaining_layer() {
        let text = lower("func size(x: (String?)?) Int { if x != null { let y = x ?? \"fallback\"\n return y.scalarCount() }\n return 9 }\nfunc main() { discard size(present(null)) }");
        assert!(text.contains("(x.unwrap()).as_deref()"), "{text}");
    }

    #[test]
    fn narrowed_optional_alias_keeps_the_remaining_layer() {
        let text = lower("func inner(x: String?) Int { return 0 }\nfunc size(x: (String?)?) Int { if x != null { let y = alias x\n return inner(y) }\n return 9 }\nfunc main() { discard size(present(null)) }");
        assert!(text.contains("(y.unwrap()).as_deref()"), "{text}");
    }

    #[test]
    fn inferred_null_payload_widens_at_an_argument() {
        let text = lower("func absent() (Never?)? { return present(null) }\nfunc consume(x: (Int?)?) {}\nfunc main() { let value = absent()\n consume(value) }");
        assert!(text.contains("value.map(|__bottom: Option<()>|"), "{text}");
    }

    #[test]
    fn inferred_null_payload_widens_at_a_return() {
        let text = lower("func absent() (Never?)? { return present(null) }\nfunc answer() (Int?)? { let value = absent()\n return value }\nfunc main() { discard answer() }");
        assert!(text.contains("return value.map(|__bottom: Option<()>|"), "{text}");
    }

    #[test]
    fn inferred_null_payload_widens_in_a_field() {
        let text = lower("func absent() (Never?)? { return present(null) }\nclass Box { value: (Int?)? }\nfunc main() { let value = absent()\n let box = Box(value: value) }");
        assert!(text.contains("value: value.map(|__bottom: Option<()>|"), "{text}");
    }

    #[test]
    fn returned_guard_is_an_owned_handle_with_a_borrowed_lifetime() {
        let text = lower("try func lock(m: Mutex[Int], unused: String) MutexGuard[Int] from m { return m.lockBlocking() or fail }\ntry func main() { let m = Mutex.create(1)\n let g = lock(alias m, \"x\") or fail\n discard g.get() }");
        assert!(text.contains("rt::Outcome<rt::Guard<'m, i64>>"), "{text}");
        assert!(!text.contains("return Ok(&"), "{text}");
    }

    #[test]
    fn mixed_optional_arguments_share_the_read_form() {
        let text = lower("pure func readBoth[T](x: T, y: T) Int => 1\nfunc size(s: String?, t: owned String?) Int => readBoth(s, t)\nfunc flipped(s: String?, t: owned String?) Int => readBoth(t, s)\nfunc main() { discard size(\"a\", \"b\")\n discard flipped(null, \"b\") }");
        assert!(text.contains("readBoth(&(s), &((t).as_deref()))"), "{text}");
        assert!(text.contains("readBoth(&((t).as_deref()), &(s))"), "{text}");
    }

    #[test]
    fn a_lookup_and_an_owned_optional_share_the_read_form() {
        let text = lower("class Token { label: String }\npure func readBoth[T](x: T, y: T) Int => 1\nfunc tokens(xs: List[Token], t: owned Token?) Int => readBoth(xs.get(0), t)\nfunc main() { let xs: List[Token] = List.default()\n discard tokens(xs, null) }");
        assert!(text.contains("readBoth(&(rt::collections::list_get_ref(xs, 0i64)), &((t).as_ref()))"), "{text}");
    }

    #[test]
    fn owned_optional_arguments_alone_keep_their_form() {
        let text = lower("pure func readBoth[T](x: T, y: T) Int => 1\nfunc size(s: owned String?, t: owned String?) Int => readBoth(s, t)\nfunc main() { discard size(\"a\", \"b\") }");
        assert!(text.contains("readBoth(&s, &t)"), "{text}");
    }

    #[test]
    fn a_type_parameter_inside_another_parameter_is_not_lent() {
        let text = lower("pure func among[T](x: T, y: T, rest: List[T]) Int => 1\nfunc size(s: String?, t: owned String?) Int { let rest: List[String?] = List.default()\n return among(s, t, rest) }\nfunc main() { discard size(\"a\", \"b\") }");
        assert!(text.contains("return among(&s, &t, "), "{text}");
        assert!(!text.contains("as_deref())"), "{text}");
    }
}

/// Fix stream F3 (v0.2.0-rc.1): native drops of generic and optional owned values, and optional guard loans.
mod native_drops_f3 {
    use super::fixture;

    fn lower(source: &str) -> String {
        let p = fixture::build(source);
        fortis_lower::lower(&p, &fortis_lower::Options {
            runtime: "../fortis-native".into(), crate_name: "f3".into(),
            file: "f3.ft".into(), decl_files: vec![], tests: false,
        }).unwrap().main_rs
    }

    fn function<'a>(code: &'a str, name: &str) -> &'a str {
        let start = code.find(&format!("pub fn {name}")).unwrap_or_else(|| panic!("{name} in {code}"));
        let end = code[start..].find("\n}\n").map_or(code.len(), |e| start + e);
        &code[start..end]
    }

    /// D-888: an annotated type parameter, at every optional depth, is a generic value its class announces.
    #[test]
    fn generic_optional_locals_drop_through_every_layer() {
        for (depth, ty) in [(1, "T?"), (2, "(T?)?"), (3, "((T?)?)?")] {
            let code = lower(&format!("func hold[T](value: owned T) {{\n let held: {ty} = move value\n}}\nfunc main() {{ hold(1) }}"));
            let body = function(&code, "hold");
            let pattern = format!("if let {}__d{} = held", "Some(".repeat(depth), ")".repeat(depth));
            assert!(body.contains(&pattern), "{body}");
            assert!(body.contains("rt::trace::drop_generic(__d)"), "{body}");
        }
    }

    /// D-889: a block whose only possible cleanup is a generic value owes its `loans-end` to that value's drop.
    #[test]
    fn a_generic_value_owes_the_blocks_loans_end() {
        let code = lower("func hold[T](value: owned T) Int {\n let held = move value\n return 1\n}\nfunc main() { discard hold(1) }");
        let body = function(&code, "hold");
        let owe = body.find("rt::trace::owe_loans_end();").unwrap_or_else(|| panic!("{body}"));
        let drop = body.find("rt::trace::drop_generic(held)").unwrap_or_else(|| panic!("{body}"));
        let settle = body.find("rt::trace::settle_loans_end();").unwrap_or_else(|| panic!("{body}"));
        assert!(owe < drop && drop < settle, "{body}");
        let plain = lower("func hold(value: owned Int) Int {\n let held = move value\n return 1\n}\nfunc main() { discard hold(1) }");
        assert!(!function(&plain, "hold").contains("owe_loans_end"), "{plain}");
    }

    /// D-890: an owned optional parameter is destroyed by move: Rust binds it without `mut`.
    #[test]
    fn an_owned_optional_parameter_is_dropped_by_move() {
        let source = "import fortis.host { Console }\nclass Token { label: String\n console: Shared[Console]\n cleanup(editable self) { self.console.print(\"drop ${self.label}\") } }\nfunc show(t: owned Token?) Int => 1\nfunc nested(t: owned (Token?)?) Int => 1\nfunc main(out: Console) {\n let console = Shared.create(move out)\n discard show(present(Token(label: \"a\", console: console.retain())))\n discard nested(present(null))\n}\n";
        let code = lower(source);
        for (name, pattern) in [("show", "if let Some(__d) = t"), ("nested", "if let Some(Some(__d)) = t")] {
            let body = function(&code, name);
            assert!(!body.contains("t.take()"), "{body}");
            assert!(body.contains(pattern), "{body}");
            assert!(body.contains("rt::trace::event(\"drop Token\")"), "{body}");
        }
    }

    /// D-891: an owned optional guard is lent to a read parameter with `as_ref`.
    #[test]
    fn an_owned_optional_guard_is_lent_with_as_ref() {
        let source = "try func maybe(m: Mutex[Int], flag: Bool) MutexGuard[Int]? from m {\n if flag {\n  let g = m.lockBlocking() or fail\n  return present(g)\n }\n return null\n}\nfunc held(g: MutexGuard[Int]?) Bool {\n return match g {\n  present(item) => true\n  null => false\n }\n}\ntry func main() {\n let m = Mutex.create(5)\n let g = maybe(alias m, true) or fail\n discard held(g)\n}\n";
        let code = lower(source);
        let body = function(&code, "fortis_main");
        assert!(body.contains(".as_ref())"), "{body}");
    }
}

#[test]
fn d1168_plain_recovery_injects_optional_result() {
    for body in ["recover 7", "recover match move e { is Boom => 7 }", "recover match move e { is Boom => { give 7 } }"] {
        let source = format!("error Boom {{\n code: \"test.boom\"\n }}\ntry func maybe() Int? {{ fail Boom() }}\nrecovers func main() {{ let b = maybe() catch e {{ {body} }}\n discard b }}\n");
        let code = lower(&source);
        assert!(code.contains("Some(7") || code.contains("Some(match"), "{code}");
    }
}
