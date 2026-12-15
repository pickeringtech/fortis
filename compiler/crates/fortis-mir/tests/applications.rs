//! D-2401: a program whose modules declare several applications keeps each one's route table, and a call of the
//! Runtime host kit's `serve` or `start` serves the application whose `run` or `start` makes it.
use fortis_mir::build::LibIndex;

#[test]
fn each_application_keeps_its_routes_and_is_served_by_its_own_run_and_start() {
    let root = fortis_names::library::repo_root();
    let dir = root.join("conformance/packages/exec.two.applications");
    // the builder runs on a thread of its own stack, as `fortisc` runs it (and the core library's build, `library_program`):
    // it recurses through each expression, and an unoptimised build's `expr_produce` frame is about 68 KiB, so app.ft's
    // deepest expression took the 2 MiB of a test harness's thread (a debug `cargo test`; dac628ef0 too)
    let program = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(fortis_mir::LIBRARY_STACK)
            .spawn_scoped(scope, || {
                let lib = LibIndex::load(&root);
                fortis_mir::build_package(&dir, dir.parent().unwrap(), &lib).unwrap_or_else(|(rs, es)| panic!("{:?} {:?}", rs, es))
            })
            .unwrap()
            .join()
            .unwrap()
    });
    let mut names: Vec<&str> = program.applications().map(|a| a.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["Admin", "Front", "Shop"]);
    let templates = |name: &str| -> Vec<String> {
        let app = program.applications().find(|a| a.name == name).unwrap();
        app.routes.iter().map(|r| r.template.clone()).collect()
    };
    assert_eq!(templates("Admin"), ["/staff", "/health", "/ready", "/metrics"]);
    assert_eq!(templates("Shop"), ["/items", "/items/{n}", "/release"]);
    // an endpoint of a module that declares a head of its own, which another head routes to, is that module's route
    assert_eq!(templates("Front"), ["/doors", "/release"]);
    assert!(program.applications().all(|a| a.routes.iter().all(|r| r.kind != "elsewhere")));
    let folders: Vec<Option<&str>> = ["Admin", "Shop", "Front"].iter().map(|n| program.applications().find(|a| a.name == *n).unwrap().files.as_ref().map(|f| f.folder.as_str())).collect();
    assert_eq!(folders, [Some("admin-files"), Some("shop-files"), None]);
    for (which, app) in program.applications().enumerate() {
        let class = program.type_def(&app.name).unwrap();
        for method in ["run", "start"] {
            let f = &class.methods.iter().find(|(m, _)| m == method).unwrap().1;
            assert!(program.is_lifecycle_wrapper(f), "{f}");
            // the caller decides, whatever the state's type says
            let (chosen, chosen_app) = program.application_for(f, Some("Shelf")).unwrap();
            assert_eq!((chosen, chosen_app.name.as_str()), (which, app.name.as_str()), "{f}");
        }
    }
    // a call the program makes itself: the head whose `state:` is the state's type, else the first
    assert_eq!(program.application_for("main::function main", Some("Shelf")).unwrap().1.name, "Shop");
    assert_eq!(program.application_for("main::function main", Some("Hall")).unwrap().1.name, "Front");
    assert_eq!(program.application_for("main::function main", None).unwrap().0, 0);
    // the typed IR's JSON keeps every application
    let again = fortis_mir::json::de_program(&fortis_mir::json::program(&program)).unwrap();
    assert_eq!(again.applications().count(), 3);
}
