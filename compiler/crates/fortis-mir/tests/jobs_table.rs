//! X-1410: the typed IR carries the jobs an `application` head lists (`HttpApp::jobs`), with each aspect's values, the
//! kit's defaults for what is not written, each parameter's place, and every `Queue[T]`'s job, for the job runner.
use fortis_mir::{HttpApp, HttpJob};

fn on_big_stack<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| std::thread::Builder::new().stack_size(fortis_mir::LIBRARY_STACK).spawn_scoped(scope, f).unwrap().join().unwrap())
}

fn job<'a>(app: &'a HttpApp, function_end: &str) -> &'a HttpJob {
    app.jobs.iter().find(|j| j.function.ends_with(function_end)).unwrap_or_else(|| panic!("{function_end}: {:?}", app.jobs))
}

#[test]
fn a_one_file_head_carries_its_jobs() {
    let root = fortis_names::library::repo_root();
    // the module as the core reads it, the head elaborated, as `fortisc` builds it
    let source = fortis_di::application::elaborate(&std::fs::read_to_string(root.join("conformance/programs/job_ok.ft")).unwrap()).text;
    let program = on_big_stack(|| {
        let lib = fortis_mir::build::LibIndex::load(&root);
        fortis_mir::build_source(&source, "job_ok.ft", &lib).unwrap_or_else(|(rs, es)| panic!("{rs:?} {es:?}"))
    });
    let app = program.http.as_ref().unwrap();
    let kinds: Vec<(&str, &str)> = app.jobs.iter().map(|j| (j.kind.as_str(), j.name.as_str())).collect();
    assert_eq!(kinds, [("job", "main.Book.sendReceipt"), ("schedule", "main.Book.purge"), ("schedule", "main.Book.refresh"), ("schedule", "main.digest")]);
    let send = job(app, "method Book.sendReceipt");
    assert!(send.on_state);
    assert_eq!((send.attempts, send.backoff_ns, send.max_backoff_ns, send.timeout_ns), (5, 2_000_000_000, 600_000_000_000, Some(10_000_000_000)));
    assert_eq!((send.concurrency, send.queue, send.every_ns, send.cron.as_deref()), (2, 1000, None, None));
    assert_eq!(fortis_types::types::base_name(send.payload.as_ref().unwrap()), Some("SendReceipt"));
    let places: Vec<(&str, &str)> = send.params.iter().map(|p| (p.name.as_str(), p.place.as_str())).collect();
    assert_eq!(places, [("receipt", "payload"), ("run", "task")]);
    let purge = job(app, "method Book.purge");
    assert_eq!((purge.cron.as_deref(), purge.every_ns, purge.attempts, purge.concurrency, purge.queue, purge.payload.is_none()), (Some("0 3 * * *"), None, 1, 1, 0, true));
    let refresh = job(app, "method Book.refresh");
    assert_eq!((refresh.every_ns, refresh.timeout_ns), (Some(300_000_000_000), Some(10_000_000_000)));
    let queue = refresh.params.iter().find(|p| p.place == "queue").unwrap();
    assert_eq!(queue.job, Some(0), "the refresh's queue is sendReceipt's");
    let digest = job(app, "function digest");
    assert!(!digest.on_state);
    assert_eq!(digest.cron.as_deref(), Some("30 7 * * MON-FRI"));
    // the route's queue is the request's, bound to the job whose payload it names
    let place = app.routes.iter().find(|r| r.template == "/orders").unwrap();
    let receipts = place.params.iter().find(|p| p.name == "receipts").unwrap();
    assert_eq!((receipts.place.as_str(), receipts.job), ("queue", Some(0)));
    // and the IR's JSON keeps them
    let again = fortis_mir::json::de_program(&fortis_mir::json::program(&program)).unwrap();
    assert_eq!(again.http.as_ref().unwrap().jobs, app.jobs);
    // `@job` and `@schedule` are metadata, as the HTTP kit's aspects are: each job is a plain function, and the aspect's
    // defaults (`retry: Retry = Retry.default()`) are read into the table, never woven into a body, so the IR names no
    // kit type the program does not define
    for label in ["method Book.sendReceipt", "method Book.purge", "method Book.refresh", "function digest"] {
        assert!(program.functions.iter().any(|f| f.label == label), "{label}");
    }
    assert!(!fortis_mir::json::program(&program).to_line().contains("Retry"));
}

#[test]
fn a_head_lists_the_jobs_another_module_declares() {
    let root = fortis_names::library::repo_root();
    let dir = root.join("conformance/packages/head.jobs.modules");
    let program = on_big_stack(|| {
        let lib = fortis_mir::build::LibIndex::load(&root);
        fortis_mir::build_package(&dir, dir.parent().unwrap(), &lib).unwrap_or_else(|(rs, es)| panic!("{rs:?} {es:?}"))
    });
    let app = program.http.as_ref().unwrap();
    assert!(app.jobs.iter().all(|j| j.kind != "elsewhere"), "{:?}", app.jobs);
    let send = job(app, "method Book.send");
    assert_eq!((send.kind.as_str(), send.attempts, send.backoff_ns, send.on_state), ("job", 3, 2_000_000_000, true));
    let hourly = job(app, "function hourly");
    assert_eq!((hourly.kind.as_str(), hourly.every_ns, hourly.on_state), ("schedule", Some(3_600_000_000_000), false));
    assert_eq!(hourly.params.iter().map(|p| (p.place.as_str(), p.job)).collect::<Vec<_>>(), [("queue", Some(0))]);
    let place = &app.routes[0];
    assert_eq!(place.params.iter().find(|p| p.name == "receipts").map(|p| (p.place.as_str(), p.job)), Some(("queue", Some(0))));
}
