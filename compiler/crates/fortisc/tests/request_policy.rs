//! The same bounded loopback proof that the Python unit suite runs, on VM and native.
use std::{path::Path, process::Command, time::Duration};

use fortis_testkit::process::{python, status_within};

#[test]
fn request_policy_backends() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    // a fresh checkout has no build directory, and no other test need have made it (D-2283)
    std::fs::create_dir_all(root.join("build")).unwrap();
    for backend in ["vm", "native"] {
        let log = root.join(format!("build/request-policy-{backend}-test.log"));
        let output = std::fs::File::create(&log).unwrap();
        let status = status_within(
            Command::new(python())
                .args(["-I", "conformance/tools/request_policy_check.py", "--backend", backend])
                .current_dir(&root)
                .stdout(output.try_clone().unwrap())
                .stderr(output),
            Duration::from_secs(25 * 60),
        );
        let ended = status.map_or("no exit within 25 minutes, so it was ended".to_string(), |s| format!("exit={s}"));
        assert!(
            status.is_some_and(|s| s.success()),
            "{backend}: {ended}; {}",
            std::fs::read_to_string(log).unwrap()
        );
    }
}
