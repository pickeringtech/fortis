use fortis_native::{host, records, Show};
use fortis_testkit::Json;

#[test]
fn reveal_writes_only_a_fingerprint_to_stderr_before_returning() {
    let out = fortis_testkit::process::output_within(std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "audit_probe", "--nocapture"])
        .env("FORTIS_K_AUDIT_PROBE", "1"), std::time::Duration::from_secs(30));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(!stdout.contains("secret.reveal"));
    assert!(!format!("{stdout}{stderr}").contains("unrepeatable-secret"));
    let rows: Vec<_> = stderr.lines().filter_map(|s| Json::parse(s).ok()).collect();
    assert_eq!(rows.len(), 3);
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(row.get("kind").and_then(Json::as_str), Some("audit"));
        assert_eq!(row.get("event").and_then(Json::as_str), Some("secret.reveal"));
        assert_eq!(row.get("at").and_then(Json::as_str), Some(if i == 0 { "src/worker.ft:12" } else if i == 1 { "src/worker.ft:24" } else { "src/notes.ft:8" }));
        let fingerprint = row.get("secret").and_then(Json::as_str).unwrap();
        assert!(fingerprint.starts_with("Secret(") && fingerprint.ends_with(')'));
        assert_eq!(fingerprint.len(), 16);
        assert!(fingerprint[7..15].bytes().all(|b| b.is_ascii_hexdigit()));
    }
    assert_eq!(rows[0].get("secret"), rows[1].get("secret"));
}

#[test]
fn audit_probe() {
    if std::env::var_os("FORTIS_K_AUDIT_PROBE").is_none() { return; }
    records::set_file("main.ft");
    records::set_decl_files(&[("worker", "src/worker.ft"), ("logged", "src/notes.ft")]);
    let secret = host::Secret::configured("unrepeatable-secret".to_string());
    let fingerprint = secret.show();
    assert_eq!(host::reveal(&secret, host::SecretAccess::default(), "worker", 12), "unrepeatable-secret");
    { let _site = records::CallSite::enter("worker", 24);
      assert_eq!(host::reveal_indirect(&secret, host::SecretAccess::default()), "unrepeatable-secret"); }
    assert_eq!(host::reveal(&secret, host::SecretAccess::default(), "aspect logged before@7 for main::method Counter.work", 8), "unrepeatable-secret");
    assert_eq!(secret.show(), fingerprint);
    records::flush();
}
