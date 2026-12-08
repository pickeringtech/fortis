//! D-1263: a package whose modules each construct web kit values (`Page`, `LocalPath`) links each kit type once, so
//! its tests build and pass natively as they do on the VM.
use std::process::Command;
use std::time::Duration;

use fortis_testkit::process::output_within;

#[test]
fn two_modules_constructing_pages_build_natively() {
    let package = std::env::temp_dir().join(format!("fortis-web-modules-{}", std::process::id()));
    std::fs::create_dir_all(package.join("src")).unwrap();
    std::fs::create_dir_all(package.join("tests")).unwrap();
    std::fs::write(package.join("project.yaml"), "schema: fortis.project/v1\nname: evidence.paths\nversion: 0.1.0\nentry: main\nexports: [main]\ndependencies:\n  fortis: \"1.0\"\n").unwrap();
    std::fs::write(package.join("src/main.ft"), "import fortis.web.ssr { Page }\nexport func page() Page => Page.redirect(\"/\")\nfunc main() {}\n").unwrap();
    std::fs::write(package.join("tests/paths.ft"), "import fortis.web.ssr { Page }\nimport evidence.paths.main { page }\ntest \"local paths in two modules\" {\n  discard page()\n  discard Page.redirect(\"/login\")\n}\n").unwrap();
    let native = output_within(Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("native").arg(&package).arg("--tests"), Duration::from_secs(300));
    let vm = output_within(Command::new(env!("CARGO_BIN_EXE_fortisc")).arg("test").arg(&package), Duration::from_secs(60));
    let _ = std::fs::remove_dir_all(&package);
    let native_text = format!("{}{}", String::from_utf8_lossy(&native.stdout), String::from_utf8_lossy(&native.stderr));
    assert!(native.status.success() && native_text.contains("observed: 1 passed, 0 failed"), "native: {native_text}");
    let vm_text = String::from_utf8_lossy(&vm.stdout);
    assert!(vm.status.success() && vm_text.contains("{\"failed\": 0, \"kind\": \"test-summary\", \"passed\": 1,"), "vm: {vm_text}");
}
