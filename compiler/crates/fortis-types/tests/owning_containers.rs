//! LR 7.9 (D-2000): the library's owning containers are one list, reference/library/owning-containers.json, read by
//! `has_drop` (the MIR keeps a statement temporary or a moved read argument of such a type, and destroys it at the
//! statement's end), by fortis-lower's `owns_cleanup_in` and by the interpreter's unit test of `destroy`. A `VariantMap`
//! was missing from `has_drop`'s copy of the list, so the VM never ran the cleanup of its values when it was a
//! temporary or a moved read argument. These tests fail when a library container is in neither of the list's halves.
use fortis_types::decls::{listed_containers, owned_arguments, owns_nothing};
use fortis_types::types::{named, named_args, Type};
use std::collections::BTreeSet;

/// Every class of library/fortis/*.ft with type parameters and no fields: the library's containers, whose values
/// only the runtime can reach.
fn fieldless_generic_classes() -> BTreeSet<String> {
    let dir = fortis_names::library::repo_root().join("library/fortis");
    let mut out = BTreeSet::new();
    for entry in std::fs::read_dir(&dir).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().and_then(|e| e.to_str()) != Some("ft") {
            continue;
        }
        let source = std::fs::read_to_string(&path).unwrap();
        let parsed = fortis_syntax::parse_module(&source).unwrap();
        let module = fortis_syntax::view::N::new(&parsed.root, &parsed.toks);
        for d in fortis_syntax::view::declarations(module) {
            let class = match d.node.find("classDecl") {
                Some(c) => c,
                None => continue,
            };
            let generic = class.kids().iter().any(|k| k.node().is_some_and(|n| n.name() == "typeParams"));
            if generic && class.find_all("fieldDecl").is_empty() {
                out.insert(d.name.clone().unwrap());
            }
        }
    }
    out
}

#[test]
fn every_library_container_is_in_the_one_list() {
    let found = fieldless_generic_classes();
    let listed = listed_containers();
    assert!(found.contains("VariantMap") && found.contains("List"), "{found:?}");
    let missing: Vec<_> = found.difference(&listed).collect();
    assert!(missing.is_empty(), "library containers missing from reference/library/owning-containers.json: {missing:?}");
    let stale: Vec<_> = listed.difference(&found).collect();
    assert!(stale.is_empty(), "listed but not a fieldless generic class of the library: {stale:?}");
    for name in &listed {
        assert!(owned_arguments(name).is_some() != owns_nothing(name), "{name} is in exactly one half");
    }
}

const SOURCE: &str = "enum Slot {\n  A\n  B\n}\n\nclass Tok {\n  n: Int\n  cleanup(editable self) {\n    discard self.n\n  }\n}\n\nfunc main() {\n  discard Tok(n: 1)\n}\n";

/// A type of the checked module, as the typer names one: by its package identity (a single file is `<single>/main`).
fn user(name: &str) -> Type {
    match named(name) {
        Type::Named(mut n) => {
            n.package = "<single>/main".into();
            Type::Named(n)
        }
        other => other,
    }
}

/// A use of `name` with `Tok` (a class with a `cleanup`) at the positions `at` and a value with none elsewhere.
fn instance(name: &str, at: &[usize]) -> Type {
    let arity = match name {
        "Map" | "OrderedMap" | "VariantMap" => 2,
        "Array" | "FixedList" => 2,
        "FixedMap" => 3,
        _ => 1,
    };
    let args = (0..arity)
        .map(|i| {
            let capacity = matches!((name, i), ("Array" | "FixedList", 1) | ("FixedMap", 2));
            if capacity {
                named("#2")
            } else if at.contains(&i) {
                user("Tok")
            } else if name == "VariantMap" && i == 0 {
                user("Slot")
            } else {
                named("Int")
            }
        })
        .collect();
    named_args(name, args)
}

#[test]
fn has_drop_reads_the_one_list() {
    let parsed = fortis_syntax::parse_module(SOURCE).unwrap();
    let (records, ()) = fortis_types::check::check_parsed_with(&parsed, "owning.ft", |t| {
        assert!(t.dc.has_drop(&user("Tok")));
        for name in listed_containers() {
            match owned_arguments(&name) {
                Some(owned) => {
                    for &i in owned {
                        assert!(t.dc.has_drop(&instance(&name, &[i])), "{name} owns its argument {i}");
                    }
                    assert!(!t.dc.has_drop(&instance(&name, &[])), "{name} of values with no cleanup");
                    // a position the container does not own (a `VariantMap`'s variants) holds no value
                    if name == "VariantMap" {
                        assert!(!owned.contains(&0));
                    }
                }
                None => assert!(!t.dc.has_drop(&instance(&name, &[0])), "{name} owns nothing"),
            }
        }
        // the review's shapes (D-2000): a temporary, an optional and a moved `VariantMap` of cleanup values
        assert!(t.dc.has_drop(&instance("VariantMap", &[1])));
        assert!(t.dc.has_drop(&Type::Optional(Box::new(instance("VariantMap", &[1])))));
        assert!(t.dc.has_drop(&named_args("List", vec![instance("VariantMap", &[1])])));
        assert!(t.dc.has_drop(&Type::Tuple(vec![instance("VariantMap", &[1]), named("Int")])));
    });
    assert!(records.is_empty(), "{records:?}");
}
