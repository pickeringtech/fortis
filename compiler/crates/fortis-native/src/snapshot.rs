//! Snapshot assertions in a native test build (Language Reference 14, X-858 to X-861): the store the test runner
//! sets up, and the check a lowered `expect value matches snapshot "name"` calls. The comparison, the files and the
//! evidence are `fortis_runtime::snapshot`, shared with the VM.
#![forbid(unsafe_code)]
use fortis_runtime::snapshot::Store;
use std::cell::RefCell;

thread_local! {
    static STORE: RefCell<Option<Store>> = const { RefCell::new(None) };
    static PACKAGE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// The store of this run: the folder and module name `fortisc native --tests` passes in `FORTIS_SNAPSHOT_DIR` and
/// `FORTIS_SNAPSHOT_MODULE` (X-860), else `snapshots/` beside the tested file; `update` is `--update-snapshots`. A
/// package's name (`FORTIS_SNAPSHOT_PACKAGE`) lets one build of a whole package name each module's files.
pub fn set_up(file: &str, update: bool) {
    PACKAGE.with(|p| *p.borrow_mut() = std::env::var("FORTIS_SNAPSHOT_PACKAGE").ok().filter(|s| !s.is_empty()));
    let mut store = match (std::env::var("FORTIS_SNAPSHOT_DIR"), std::env::var("FORTIS_SNAPSHOT_MODULE")) {
        (Ok(dir), Ok(module)) => Store {
            dir: dir.into(),
            shown: std::env::var("FORTIS_SNAPSHOT_SHOWN").unwrap_or_else(|_| "snapshots".into()),
            module,
            update,
        },
        _ => Store::for_file(std::path::Path::new(&std::env::var("FORTIS_TEST_SOURCE").unwrap_or_else(|_| file.to_string())), update),
    };
    store.update = update;
    STORE.with(|s| *s.borrow_mut() = Some(store));
}

/// Compare `text` with snapshot `name` of `module` (the program's module key): None when it matches (or was written),
/// else the failure message of the assertion at `line`.`column`.
pub fn check(module: &str, name: &str, text: &str, line: u32, column: u32) -> Option<String> {
    let mut store = STORE.with(|s| s.borrow().clone()).unwrap_or_else(|| Store::for_file(std::path::Path::new("main.ft"), false));
    if let Some(m) = PACKAGE.with(|p| p.borrow().clone()).and_then(|p| module.strip_prefix(&format!("{p}.")).map(str::to_string)) {
        store.module = m;
    }
    store.check(name, text).err().map(|e| fortis_runtime::snapshot::message(line, column, &e))
}
