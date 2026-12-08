//! D-872: the native test executable refuses an option it does not handle, coverage's among them, where it once
//! ignored every unknown option and passed; the VM's runner, which shares its command line, still skips them.
use fortis_runtime::testing::Options;

fn parse(args: &[&str], backend: &str) -> Result<Options, String> {
    Options::parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>(), "fortis test unit.ft".into(), backend)
}

#[test]
fn the_native_runner_refuses_an_option_it_does_not_handle() {
    for unknown in [&["--coverage"][..], &["--coverage-min", "90"], &["--coverage-out", "cover.lcov"], &["--bogus-flag"]] {
        let e = parse(unknown, "native").unwrap_err();
        assert!(e.starts_with(unknown[0]) && e.contains("fortis test and fortisc test"), "{e}");
        assert!(parse(unknown, "vm").is_ok(), "{unknown:?}");
    }
}

#[test]
fn the_native_runner_keeps_the_options_it_handles() {
    let o = parse(&["--test", "one", "--case", "row", "--seed", "7", "--cases", "5", "--budget", "100", "--fuzz", "--update-snapshots"], "native").unwrap();
    assert_eq!((o.test.as_deref(), o.case.as_deref(), o.seed, o.cases, o.budget, o.fuzz, o.update_snapshots), (Some("one"), Some("row"), Some(7), 5, 100, true, true));
}
