//! The module that writes a name decides what it means (LR 4.3), in programs of several modules run on the VM and compared
//! with the output their fixtures expect: the packages step checks those programs and does not run them.
use fortis_mir::build::LibIndex;

fn run(package: &str) {
    let package = package.to_string();
    // the builder recurses through expressions, deeper than a test thread's stack in an unoptimised build
    std::thread::Builder::new().stack_size(64 * 1024 * 1024).spawn(move || {
        let root = fortis_names::library::repo_root();
        let dir = root.join("conformance/packages").join(&package);
        let lib = LibIndex::load(&root);
        let program = fortis_mir::build_package(&dir, dir.parent().unwrap(), &lib).unwrap_or_else(|(records, errors)| panic!("{records:?} {errors:?}"));
        let program = fortis_mir::link(program, &fortis_mir::library_program(&root, &lib));
        let seen = fortis_vm::run_main(&program, &package, &[], &Default::default());
        let expect = fortis_diag::Json::parse(&std::fs::read_to_string(dir.join("expect.json")).unwrap()).unwrap();
        assert_eq!(seen.out.join("|"), expect.get("expected").unwrap().as_str().unwrap());
    }).unwrap().join().unwrap();
}

/// D-2359, D-2366: an aspect's defaults, its base's arguments and bare variants are the declaring module's.
#[test]
fn a_default_means_what_its_module_wrote() { run("exec.writernames"); }

#[test]
fn a_bare_variant_is_its_declared_enum_s() { run("exec.enumowner"); }

/// D-2371: a specialisation's base is the aspect its own module imports, never one the applying module has.
#[test]
fn an_imported_base_is_the_specialising_module_s() { run("exec.aspect.imported.base"); }
