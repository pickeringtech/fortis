//! v0.3 R5, R10, R20 (X-923): the VM answers requests with a program's values, through the dispatcher, without a
//! socket: conformance/programs/http_dispatch_ok.ft's route table (fortis-mir's `HttpApp`) and the VM's `Handlers`,
//! with the callers the interpreter's peer test gives (tests/python/http_kit/test_program_host.py), so the auth step
//! that a served program reaches only with an authenticator is checked too.
use fortis_mir::model::Program;
use fortis_runtime::dispatch::{dispatch, Host, Phase, Request};
use fortis_runtime::metrics::Registry;
use fortis_vm::http::{routes, VmHandlers};
use fortis_vm::machine::Vm;
use fortis_vm::value::Value;

const PROGRAM: &str = "conformance/programs/http_dispatch_ok.ft";

fn program() -> Program { program_at(PROGRAM) }

fn program_at(path: &str) -> Program {
    let root = fortis_names::library::repo_root();
    let lib = fortis_mir::build::LibIndex::load(&root);
    let core = fortis_mir::library_program(&root, &lib);
    // the module as the core reads it: the head elaborated to the class whose `run` and `start` call the host
    let src = fortis_di::application::elaborate(&std::fs::read_to_string(root.join(path)).unwrap()).text;
    let p = fortis_mir::build_source(&src, PROGRAM, &lib).unwrap_or_else(|(r, e)| panic!("{:?} {:?}", r.first().map(|r| (&r.code, &r.message)), e.first().map(|e| &e.message)));
    // the route table survives the IR's JSON form
    assert_eq!(fortis_mir::json::de_program(&fortis_mir::json::program(&p)).unwrap(), p);
    fortis_mir::link(p, &core)
}

fn value(vm: &mut Vm, f: &str, args: Vec<(String, Value)>) -> Value {
    let fi = vm.func_index(f).unwrap_or_else(|_| panic!("no {f}"));
    vm.call(fi, args, &[]).unwrap_or_else(|_| panic!("{f} failed"))
}

struct Answer {
    status: u16,
    body: String,
    headers: Vec<(String, String)>,
}

fn ask(p: &Program, ready: bool, authenticator: bool, who: Option<&str>, method: &str, target: &str, body: &str) -> Answer {
    let mut vm = Vm::new(p, PROGRAM);
    let state = value(&mut vm, "main::function testBook", vec![("ready".into(), Value::Bool(ready))]);
    let identity = who.map(|f| value(&mut vm, &format!("main::function {f}"), vec![]));
    let app = p.http.as_ref().expect("the route table");
    let table = routes(p, app);
    let registry = Registry::new();
    let host = Host { routes: &table, phase: Phase::Serving, authenticator, metrics: &registry };
    // the caller is given to `dispatch` here, so the handlers need no authenticator of their own
    let mut h = VmHandlers::new(&mut vm, app, state, None, None);
    let out = dispatch(&host, &Request { secure: false, method: method.into(), target: target.into(), headers: vec![], body: body.into(), ..Request::default() }, identity, "r-1", &mut h);
    Answer { status: out.response.status, body: out.response.body, headers: out.response.headers }
}

fn code(a: &Answer) -> String {
    fortis_diag::Json::parse(&a.body).ok().and_then(|j| j.get("code").and_then(|c| c.as_str()).map(str::to_string)).unwrap_or_default()
}

#[test]
fn the_vm_answers_with_the_programs_values() {
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            let p = program();
            let app = p.http.as_ref().unwrap();
            let shape: Vec<(&str, &str)> = app.routes.iter().map(|r| (r.method.as_str(), r.template.as_str())).collect();
            assert_eq!(shape, [("GET", "/orders/{id}"), ("POST", "/orders"), ("GET", "/orders"), ("POST", "/notes"), ("GET", "/prices/{item}"), ("GET", "/release"), ("GET", "/health"), ("GET", "/ready"), ("GET", "/metrics")]);
            let places: Vec<(&str, &str)> = app.routes[1].params.iter().map(|q| (q.name.as_str(), q.place.as_str())).collect();
            assert_eq!(places, [("who", "who"), ("request", "context"), ("quantity", "body")]);
            assert!(app.routes[3].params[0].whole && app.routes[3].params[0].lenient);
            assert!(!app.routes[1].params[2].whole, "an Int body parameter is a member of the body");

            // a path parameter and the caller; a declared failure takes its status
            let a = ask(&p, true, true, Some("reader"), "GET", "/orders/3", "");
            assert_eq!((a.status, a.body.as_str()), (200, "31"));
            assert!(a.headers.contains(&("X-Request-Id".into(), "r-1".into())));
            let a = ask(&p, true, true, Some("reader"), "GET", "/orders/9", "");
            assert_eq!((a.status, code(&a)), (404, "orders.no_such_order".into()));

            // authorisation: no caller, a caller the rule refuses, one it grants; no authenticator, no caller
            assert_eq!(ask(&p, true, true, None, "POST", "/orders", r#"{"quantity":2}"#).status, 401);
            assert_eq!(ask(&p, true, true, Some("reader"), "POST", "/orders", r#"{"quantity":2}"#).status, 403);
            let a = ask(&p, true, true, Some("writer"), "POST", "/orders", r#"{"quantity":2}"#);
            assert_eq!((a.status, a.body.as_str()), (201, "2"));
            assert_eq!(ask(&p, true, false, Some("reader"), "GET", "/orders/1", "").status, 401);

            // a body that does not decode is 422; a declared failure mapped to 422
            for (body, want) in [(r#"{"quantity":0}"#, "refinement.out_of_range"), (r#"{"quantity":"2"}"#, "codec.invalid"), (r#"{"quantity":2,"x":1}"#, "codec.unknown_field")] {
                let a = ask(&p, true, true, Some("writer"), "POST", "/orders", body);
                assert_eq!((a.status, code(&a)), (422, want.to_string()), "{body}");
            }
            let a = ask(&p, true, true, Some("writer"), "POST", "/orders", r#"{"quantity":99}"#);
            assert_eq!((a.status, code(&a)), (422, "orders.too_many".into()));

            // query parameters, a lenient whole body, an envelope
            assert_eq!(ask(&p, true, true, None, "GET", "/orders?page=2&sort=name", "").body, r#""page 2 by name""#);
            assert_eq!(ask(&p, true, true, None, "GET", "/orders", "").body, r#""page 1 by id""#);
            assert_eq!(ask(&p, true, true, None, "GET", "/orders?page=0", "").status, 422);
            let a = ask(&p, true, true, None, "POST", "/notes", r#"{"text":"hello","colour":"red"}"#);
            assert_eq!((a.status, a.body.as_str()), (200, r#""hello""#));
            let a = ask(&p, true, true, None, "GET", "/prices/tea", "");
            assert_eq!((a.status, a.body.as_str()), (200, "250"));
            let a = ask(&p, true, true, None, "GET", "/prices/cake", "");
            assert_eq!((a.status, a.body.as_str()), (404, ""));

            // the operations, and readiness from the head's check
            assert_eq!(ask(&p, true, true, None, "GET", "/health", "").body, r#""ok""#);
            assert_eq!(ask(&p, true, true, None, "GET", "/ready", "").status, 200);
            assert_eq!(ask(&p, false, true, None, "GET", "/ready", "").status, 503);
            assert_eq!(ask(&p, true, true, None, "GET", "/nothing", "").status, 404);
            assert_eq!(ask(&p, true, true, None, "DELETE", "/orders", "").status, 405);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn async_handlers_return_values_and_restore_the_caller_scheduler() {
    std::thread::Builder::new().stack_size(256 << 20).spawn(|| {
        let p = program_at("conformance/programs/http_async_dispatch_served.ft");
        let a = ask(&p, true, false, None, "GET", "/release", "");
        assert_eq!((a.status, a.body.as_str()), (200, "\"1.4.0\""));
    }).unwrap().join().unwrap();
}

#[test]
fn route_observation_and_fallback_match_synchronous_handlers() {
    use fortis_runtime::dispatch::Handlers;
    std::thread::Builder::new().stack_size(256 << 20).spawn(|| {
        for kind in ["sync", "async"] {
            let path = format!("conformance/programs/http_{kind}_forms_matrix_served.ft");
            let p = program_at(&path);
            let app = p.http.as_ref().unwrap();
            let mut vm = Vm::new(&p, &path);
            let original = vm.sched();
            {
                let mut handlers = VmHandlers::new(&mut vm, app, Value::Void, None, None);
                let response = handlers.call(0, vec![], "observe", "/functionPlainGet").unwrap();
                assert_eq!(response.json.as_deref(), Some("1"));
                let route = app.routes.iter().position(|r| r.template == "/fallback").unwrap();
                let response = handlers.call(route, vec![], "fallback", "/fallback").unwrap();
                assert_eq!(response.variant.as_deref(), Some("Unavailable"));
            }
            assert!(std::sync::Arc::ptr_eq(vm.sched.as_ref().unwrap(), &original));
            let frames: Vec<_> = vm.reports.iter().filter(|r| r.iter().any(|(k,v)| k=="kind" && v=="observation-frame")).collect();
            assert_eq!(frames.len(), 1, "{:?}", vm.reports);
            let failures: Vec<_> = vm.reports.iter().filter(|r| r.iter().any(|(k,v)| k=="kind" && v=="runtime-failure")).collect();
            assert_eq!(failures.len(), 1, "{:?}", vm.reports);
        }
    }).unwrap().join().unwrap();
}
